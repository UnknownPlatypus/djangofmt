use std::borrow::Cow;
use std::iter;

use djangofmt_syntax::dtl::{filter_expression, is_space, tag_name};
use markup_fmt::ast::NativeAttribute;

use crate::Checker;
use crate::registry::{Rule, RuleCategory};
use crate::violation::{Violation, ViolationMetadata, derive_message_formats};

/// ## What it does
/// Checks for `{{ }}` in htmx attribute values that htmx evaluates as JavaScript.
///
/// ## Why is this bad?
/// HTML escaping does not protect these values. The browser decodes `&#x27;` back to `'` before
/// htmx reads the attribute, so interpolated data can end the string it is in and run as code,
/// which allows cross-site scripting (XSS) attacks.
///
/// htmx evaluates `hx-on:*`, `hx-vars` and `hx-live`, the `[filter]` of an `hx-trigger`, and any
/// `hx-vals`, `hx-headers` or `hx-request` value with a `js:` prefix. Data at the start of those
/// last three can supply the prefix itself.
///
/// Data is safe in a `data-*` attribute that the code reads. `escapejs` also protects it, but only
/// inside single or double quotes: it leaves `alert(1)` and `${alert(1)}` unchanged. In Jinja,
/// `tojson` needs the opposite, no quotes around it, and either a single-quoted attribute or a
/// `forceescape` filter after it.
/// Primary keys, constants and filters with a fixed output such as `length` are not reported.
///
/// ## Example
/// ```html
/// <button hx-on:click="remove('{{ item.name }}')">Remove</button>
/// ```
///
/// Use instead:
/// ```html
/// <button data-name="{{ item.name }}" hx-on:click="remove(this.dataset.name)">Remove</button>
/// ```
///
/// ## Options
/// - `lint.unsafe-js-interpolation.safe-filters`
///
/// ## References
/// - [htmx 2: Security](https://htmx.org/docs/#security)
/// - [htmx 4: Security best practices](https://four.htmx.org/docs/security/best-practices)
/// - [Django template filters: `escapejs`](https://docs.djangoproject.com/en/stable/ref/templates/builtins/#escapejs)
/// - [OWASP: Cross Site Scripting Prevention](https://cheatsheetseries.owasp.org/cheatsheets/Cross_Site_Scripting_Prevention_Cheat_Sheet.html)
#[derive(Debug, PartialEq, Eq, ViolationMetadata)]
#[violation_metadata(preview_since = "NEXT_DJANGOFMT_VERSION")]
pub struct UnsafeJsInterpolation {
    pub attribute: String,
    pub kind: InterpolationViolation,
}

#[derive(Debug, PartialEq, Eq)]
pub enum InterpolationViolation {
    /// Nothing escapes the data for JavaScript.
    Unescaped,
    /// `escapejs` outside a single or double-quoted string.
    MisplacedEscapejs,
    /// `tojson` where its own double quotes end the string or the attribute.
    MisplacedTojson,
    /// The data starts the value, so it can supply the `js:` prefix.
    Prefix,
}

impl Violation for UnsafeJsInterpolation {
    const RULE: Rule = Rule::UnsafeJsInterpolation;
    const CATEGORY: RuleCategory = RuleCategory::Suspicious;

    #[derive_message_formats]
    fn message(&self) -> Cow<'static, str> {
        let Self { attribute, kind } = self;
        match kind {
            InterpolationViolation::Unescaped => {
                format!("Interpolated data runs as JavaScript in `{attribute}`").into()
            }
            InterpolationViolation::MisplacedEscapejs => {
                format!("Misplaced `escapejs` leaves interpolated data unsafe in `{attribute}`")
                    .into()
            }
            InterpolationViolation::MisplacedTojson => {
                format!("Misplaced `tojson` leaves interpolated data unsafe in `{attribute}`")
                    .into()
            }
            InterpolationViolation::Prefix => {
                format!("Interpolated data can start `{attribute}` with `js:` and run").into()
            }
        }
    }

    fn help(&self) -> Option<Cow<'static, str>> {
        Some(
            match self.kind {
                InterpolationViolation::Unescaped => "Read it from a `data-*` attribute instead",
                InterpolationViolation::MisplacedEscapejs => {
                    "Put it inside a single or double-quoted string"
                }
                InterpolationViolation::MisplacedTojson => {
                    "Use it without quotes, in a single-quoted attribute"
                }
                InterpolationViolation::Prefix => "Start the value with literal text such as `{`",
            }
            .into(),
        )
    }
}

/// The prefixes that make htmx evaluate a value, which it matches case-sensitively.
const JS_PREFIXES: [&str; 2] = ["js:", "javascript:"];

/// Filters whose output the data cannot choose.
const FIXED_OUTPUT_FILTERS: [&str; 2] = ["length", "int"];

/// Filters that keep a value a user cannot choose that way.
const NEUTRAL_FILTERS: [&str; 7] = [
    "add",
    "default",
    "default_if_none",
    "escapejs",
    "stringformat",
    "tojson",
    "unlocalize",
];

/// Filters on HTML escaping, which the browser undoes before htmx reads the attribute.
const HTML_FILTERS: [&str; 4] = ["safe", "escape", "e", "force_escape"];

/// The caller guarantees `attr` is outside a Jinja `{% raw %}` body.
pub fn check(checker: &Checker<'_>, attr: &NativeAttribute<'_>) {
    // Every attribute gets here, so its first byte is all that is tested in line.
    if matches!(attr.name.as_bytes(), [b'h' | b'H' | b'd' | b'D', ..]) {
        check_htmx(checker, attr);
    }
}

/// The attribute name past its `hx-` or `data-hx-`.
fn htmx_name(name: &str) -> Option<&str> {
    let name = strip_prefix_ignore_case(name, "data-").unwrap_or(name);
    strip_prefix_ignore_case(name, "hx-")
}

fn strip_prefix_ignore_case<'s>(name: &'s str, prefix: &str) -> Option<&'s str> {
    let (head, rest) = name.split_at_checked(prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then_some(rest)
}

#[cold]
fn check_htmx(checker: &Checker<'_>, attr: &NativeAttribute<'_>) {
    let (Some((value, _)), Some(name)) = (attr.value, htmx_name(attr.name)) else {
        return;
    };
    if !value.contains("{{") {
        return;
    }
    let name = name.to_ascii_lowercase();
    // htmx 4 accepts both suffixes, in this order.
    let name = name
        .trim_end_matches(":append")
        .trim_end_matches(":inherited");
    match name {
        "trigger" => {
            for filter in trigger_filters(value) {
                check_code(checker, attr, filter);
            }
        }
        "vals" | "headers" | "request" => {
            let (suppliers, code) = js_prefix(value);
            for tag in suppliers {
                let kind = match output(checker, tag) {
                    Output::Safe => continue,
                    Output::ToJson { escaped } if escaped || attr.quote == Some('\'') => continue,
                    Output::ToJson { .. } => InterpolationViolation::MisplacedTojson,
                    Output::EscapeJs | Output::Raw => InterpolationViolation::Prefix,
                };
                report(checker, attr, tag, kind);
            }
            if let Some(code) = code {
                check_code(checker, attr, code);
            }
        }
        "vars" | "on" | "live" => check_code(checker, attr, value),
        _ if ["on:", "on-", "live:"]
            .iter()
            .any(|prefix| name.starts_with(prefix)) =>
        {
            check_code(checker, attr, value);
        }
        _ => {}
    }
}

/// The literal text before a position in a value, along one branch of each `{% if %}`.
#[derive(Default)]
struct Lead {
    text: String,
    before_if: Vec<String>,
}

impl Lead {
    fn enter_tag(&mut self, name: &str) {
        match name {
            "if" => self.before_if.push(self.text.clone()),
            "elif" | "else" => {
                if let Some(text) = self.before_if.last() {
                    self.text.clone_from(text);
                }
            }
            // No branch may render, so what follows can be right after the text before them.
            "endif" => {
                if let Some(text) = self.before_if.pop() {
                    self.text = text;
                }
            }
            _ => {}
        }
    }
}

/// The `[filter]` following the event name of each comma-separated trigger.
/// Brackets elsewhere belong to a CSS selector, as in `click from:[data-menu]`.
fn trigger_filters(value: &str) -> Vec<&str> {
    let mut filters = Vec::new();
    // The current trigger, without its brackets.
    let mut trigger = Lead::default();
    let (mut filter_start, mut depth, mut quote) = (0, 0usize, None);
    for (at, piece) in pieces(value) {
        match piece {
            Piece::Char('[') if quote.is_none() => {
                if depth == 0 {
                    filter_start = at;
                }
                depth += 1;
            }
            Piece::Char(']') if depth > 0 && quote.is_none() => {
                depth -= 1;
                // An event name, or `every` and its interval.
                let words = if trigger.text.trim_start().starts_with("every ") {
                    2
                } else {
                    1
                };
                if depth == 0 && trigger.text.split_whitespace().count() <= words {
                    filters.push(&value[filter_start..at]);
                }
            }
            Piece::Char(c) if depth > 0 => track_quote(&mut quote, c),
            // Not a comma inside a selector list, as in `click from:(.a, .b)`.
            Piece::Char(',')
                if trigger.text.rfind(['(', '{']) <= trigger.text.rfind([')', '}']) =>
            {
                trigger.text.clear();
            }
            Piece::Char(c) => trigger.text.push(c),
            Piece::Tag(name) => trigger.enter_tag(name),
            Piece::Interpolation(_) => {}
        }
    }
    filters
}

/// The `{{ }}` that can supply the `js:` prefix of `value`, and the code from the `:` of a literal one.
fn js_prefix(value: &str) -> (Vec<&str>, Option<&str>) {
    let mut suppliers = Vec::new();
    let mut lead = Lead::default();
    for (at, piece) in pieces(value) {
        match piece {
            Piece::Char(c) if lead.text.is_empty() && is_space(c) => {}
            Piece::Char(c) => {
                lead.text.push(c);
                if JS_PREFIXES.contains(&lead.text.as_str()) {
                    return (suppliers, Some(&value[at..]));
                }
            }
            Piece::Interpolation(tag) => {
                if JS_PREFIXES
                    .iter()
                    .any(|prefix| prefix.starts_with(&lead.text))
                {
                    suppliers.push(tag);
                }
                lead.text.push_str(tag);
            }
            Piece::Tag(name) => lead.enter_tag(name),
        }
    }
    (suppliers, None)
}

/// Reports each `{{ }}` of `code`, a JavaScript source, that its filters leave unprotected.
// shortcut: comments, regex literals and `${}` nesting are read as plain code,
// upgrade to a JavaScript lexer if one of them misreports on a real template.
fn check_code(checker: &Checker<'_>, attr: &NativeAttribute<'_>, code: &str) {
    let mut quote = None;
    let mut escaped = false;
    for (at, piece) in pieces(code) {
        match piece {
            Piece::Interpolation(tag) => {
                escaped = false;
                let kind = match output(checker, tag) {
                    Output::Safe => continue,
                    Output::EscapeJs if matches!(quote, Some('\'' | '"')) => continue,
                    Output::ToJson { escaped }
                        if (escaped || attr.quote == Some('\''))
                            && matches!(quote, None | Some('\'')) =>
                    {
                        continue;
                    }
                    Output::EscapeJs => InterpolationViolation::MisplacedEscapejs,
                    Output::ToJson { .. } => InterpolationViolation::MisplacedTojson,
                    Output::Raw => InterpolationViolation::Unescaped,
                };
                report(checker, attr, tag, kind);
            }
            Piece::Tag(_) => {}
            Piece::Char(_) if escaped => escaped = false,
            Piece::Char('\\') => escaped = true,
            Piece::Char(c) => {
                track_quote(&mut quote, entity_quote(&code[at..]).unwrap_or(c));
            }
        }
    }
}

/// Updates the `quote` of the JavaScript string a position is in, if any, for the next character.
fn track_quote(quote: &mut Option<char>, c: char) {
    if *quote == Some(c) {
        *quote = None;
    } else if quote.is_none() && matches!(c, '\'' | '"' | '`') {
        *quote = Some(c);
    }
}

/// The quote `text` starts with when an HTML entity spells it.
fn entity_quote(text: &str) -> Option<char> {
    [
        ("&quot;", '"'),
        ("&#34;", '"'),
        ("&apos;", '\''),
        ("&#39;", '\''),
        ("&#039;", '\''),
        ("&#x27;", '\''),
    ]
    .into_iter()
    .find_map(|(entity, quote)| text.starts_with(entity).then_some(quote))
}

fn report(
    checker: &Checker<'_>,
    attr: &NativeAttribute<'_>,
    tag: &str,
    kind: InterpolationViolation,
) {
    checker.report_diagnostic(
        &UnsafeJsInterpolation {
            attribute: attr.name.to_owned(),
            kind,
        },
        checker.source_span(tag),
    );
}

enum Piece<'s> {
    Char(char),
    /// A whole `{{ }}`, delimiters included.
    Interpolation(&'s str),
    /// The name of a `{% %}`.
    Tag(&'s str),
}

/// The characters of `text` with each `{{ }}` and `{% %}` as one piece, leaving out `{# #}`.
fn pieces(text: &str) -> impl Iterator<Item = (usize, Piece<'_>)> {
    let mut rest = text;
    iter::from_fn(move || {
        loop {
            let at = text.len() - rest.len();
            let (open, end) = match rest.get(..2) {
                Some(open @ "{{") => (open, interpolation_end(rest)),
                Some(open @ "{%") => (open, rest.find("%}")),
                Some(open @ "{#") => (open, rest.find("#}")),
                _ => {
                    let mut chars = rest.chars();
                    let c = chars.next()?;
                    rest = chars.as_str();
                    return Some((at, Piece::Char(c)));
                }
            };
            let tag;
            (tag, rest) = rest.split_at(end.map_or(rest.len(), |end| end + 2));
            match open {
                "{{" => return Some((at, Piece::Interpolation(tag))),
                "{%" => {
                    let content = tag.trim_matches(['{', '%', '}', '-', '+']);
                    return Some((at, Piece::Tag(tag_name(content))));
                }
                _ => {}
            }
        }
    })
}

/// Where the `}}` closing the `{{ }}` at the start of `text` is, past those of a Jinja dict.
fn interpolation_end(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (at, pair) in text.as_bytes().windows(2).enumerate().skip(2) {
        match pair {
            [b'{', _] => depth += 1,
            [b'}', b'}'] if depth == 0 => return Some(at),
            [b'}', _] => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    text.find("}}")
}

/// What a `{{ }}` writes, by the filter that has the last word on it.
enum Output {
    /// Text that cannot run as code, wherever it is.
    Safe,
    EscapeJs,
    /// `escaped` when the double quotes it writes are safe in a double-quoted attribute.
    ToJson {
        escaped: bool,
    },
    Raw,
}

fn output(checker: &Checker<'_>, tag: &str) -> Output {
    let expr = tag
        .trim_matches(['{', '}'])
        .trim_matches(['-', '+'])
        .trim_matches(is_space);
    if is_fixed(expr) {
        return Output::Safe;
    }
    let outline = outline(expr);
    let mut terms = outline.split('|').map(str::trim);
    // Jinja applies a filter to the last operand only, as in `name ~ other|tojson`.
    if terms.clone().any(|term| term.contains([' ', '~', '+'])) {
        return Output::Raw;
    }
    terms.next();
    let mut filters = terms.rev().filter(|filter| !HTML_FILTERS.contains(filter));
    let settings = &checker.context().settings().unsafe_js_interpolation;
    match filters.next() {
        Some("escapejs") => Output::EscapeJs,
        Some("tojson") => Output::ToJson { escaped: false },
        Some("forceescape") if filters.next() == Some("tojson") => Output::ToJson { escaped: true },
        // The outline drops a literal argument, so this is `yesno` without a variable one.
        Some("yesno" | "yesno:") => Output::Safe,
        Some(name)
            if FIXED_OUTPUT_FILTERS.contains(&name)
                || settings.safe_filters.iter().any(|safe| safe == name) =>
        {
            Output::Safe
        }
        _ => Output::Raw,
    }
}

/// `expr` without its strings and what its brackets hold.
fn outline(expr: &str) -> String {
    let mut outline = String::new();
    let mut quote = None;
    let mut depth = 0usize;
    for c in expr.chars() {
        match c {
            _ if quote == Some(c) => quote = None,
            _ if quote.is_some() => {}
            '"' | '\'' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => outline.push(c),
            _ => {}
        }
    }
    outline
}

/// Whether the template author or the database picks what `expr` writes, rather than a user.
fn is_fixed(expr: &str) -> bool {
    let Some(expression) = filter_expression(expr) else {
        // A Jinja conditional, such as `"active" if item.active else ""`.
        return expr.split_once(" if ").is_some_and(|(value, rest)| {
            is_fixed(value.trim())
                && rest
                    .split_once(" else ")
                    .is_none_or(|(_, other)| is_fixed(other.trim()))
        });
    };
    is_fixed_value(expression.var)
        && expression.filters.iter().all(|filter| {
            (NEUTRAL_FILTERS.contains(&filter.name) || HTML_FILTERS.contains(&filter.name))
                && filter.arg.is_none_or(is_fixed_value)
        })
}

fn is_fixed_value(var: &str) -> bool {
    let is_constant = var
        .starts_with(|c: char| matches!(c, '"' | '\'' | '-' | '+') || c.is_ascii_digit())
        || var.starts_with("_(")
        || matches!(var, "True" | "False" | "None" | "csrf_token");
    let is_counter = var
        .strip_prefix("forloop.")
        .or_else(|| var.strip_prefix("loop."))
        .is_some_and(|path| {
            matches!(
                path.trim_start_matches("parentloop.")
                    .trim_start_matches("rev")
                    .trim_end_matches('0'),
                "counter" | "index"
            )
        });
    // Query parameters and cookies can be named like a primary key.
    let is_key = matches!(var.rsplit(['.', '_']).next(), Some("id" | "pk"))
        && (!var.starts_with("request.") || var.starts_with("request.user."));
    is_constant || is_counter || is_key
}
