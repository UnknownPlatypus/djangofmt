use std::borrow::Cow;
use std::{iter, mem};

use djangofmt_syntax::dtl::{FilterExpression, filter_expression, is_number, is_space, tag_name};
use markup_fmt::Language;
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
/// `tojson` needs the opposite, no quotes around it, in a single-quoted attribute or, with a
/// `forceescape` filter after it, a double-quoted one.
/// Constants, loop counters and filters with a fixed output such as `length` are not reported.
/// A primary key is reported like any other data, since it can be a string.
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
pub struct UnsafeJsInterpolation<'a> {
    pub attribute: &'a str,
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

impl Violation for UnsafeJsInterpolation<'_> {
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

/// The caller guarantees `attr` is outside a Jinja `{% raw %}` body.
pub fn check(checker: &Checker<'_>, attr: &NativeAttribute<'_>) {
    if let Some(name) = htmx_name(attr.name) {
        check_htmx(checker, attr, name);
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
fn check_htmx(checker: &Checker<'_>, attr: &NativeAttribute<'_>, name: &str) {
    let Some((value, _)) = attr.value.filter(|(value, _)| value.contains("{{")) else {
        return;
    };
    let language = checker.context().language();
    let name = name.to_ascii_lowercase();
    // Up to an event, as in `hx-on:click` or `hx-on-click`,
    // or an htmx 4 suffix such as `:inherited`.
    match name.split([':', '-']).next() {
        Some("trigger") => {
            for filter in trigger_filters(value, language) {
                check_code(checker, attr, filter);
            }
        }
        Some("vals" | "headers" | "request") => {
            let (suppliers, code) = js_prefix(value, language);
            for tag in suppliers {
                check_tag(checker, attr, tag, [None], true);
            }
            if let Some(code) = code {
                check_code(checker, attr, code);
            }
        }
        Some("on" | "vars" | "live") => check_code(checker, attr, value),
        _ => {}
    }
}

/// The states a scan of a value can be in at a position, one per path through its `{% if %}`s.
struct Paths<S> {
    states: Vec<S>,
    open: Vec<Branches<S>>,
}

/// An `{% if %}` that has not ended yet.
struct Branches<S> {
    before: Vec<S>,
    /// Where its finished branches end.
    ends: Vec<S>,
    has_else: bool,
}

impl<S: Default> Default for Paths<S> {
    fn default() -> Self {
        Self {
            states: vec![S::default()],
            open: Vec::new(),
        }
    }
}

impl<S: Clone + Ord> Paths<S> {
    fn enter_tag(&mut self, name: &str) {
        match name {
            "if" => self.open.push(Branches {
                before: self.states.clone(),
                ends: Vec::new(),
                has_else: false,
            }),
            "elif" | "else" => {
                if let Some(branches) = self.open.last_mut() {
                    branches.ends.append(&mut self.states);
                    self.states.clone_from(&branches.before);
                    branches.has_else |= name == "else";
                }
            }
            "endif" => {
                if let Some(branches) = self.open.pop() {
                    self.states.extend(branches.ends);
                    // Without an `{% else %}`, no branch may run.
                    if !branches.has_else {
                        self.states.extend(branches.before);
                    }
                    self.states.sort_unstable();
                    self.states.dedup();
                }
            }
            _ => {}
        }
    }
}

/// The `[filter]` following the event name of each comma-separated trigger.
/// Brackets elsewhere belong to a CSS selector, as in `click from:[data-menu]`.
fn trigger_filters(value: &str, language: Language) -> Vec<&str> {
    let mut filters = Vec::new();
    // The current trigger, without its brackets.
    let mut trigger = Paths::<String>::default();
    let (mut filter_start, mut depth, mut js) = (0, 0usize, Js::default());
    for (at, piece) in pieces(value, language) {
        match piece {
            Piece::Char('[') if js == Js::default() => {
                if depth == 0 {
                    filter_start = at;
                }
                depth += 1;
            }
            Piece::Char(']') if depth > 0 && js == Js::default() => {
                depth -= 1;
                // An event name, or `every` and its interval.
                let ends_event = |text: &String| {
                    let words: Vec<_> = text.split_whitespace().collect();
                    matches!(words[..], [] | [_] | ["every", _])
                };
                if depth == 0 && trigger.states.iter().any(ends_event) {
                    filters.push(&value[filter_start..at]);
                }
            }
            Piece::Char(_) if depth > 0 => js.read(&value[at..]),
            Piece::Char(c) => {
                for text in &mut trigger.states {
                    // Not a comma inside a selector list, as in `click from:(.a, .b)`.
                    if c == ',' && text.rfind(['(', '{']) <= text.rfind([')', '}']) {
                        text.clear();
                    } else {
                        text.push(c);
                    }
                }
            }
            Piece::Tag(name) => trigger.enter_tag(name),
            Piece::Interpolation(_) => {}
        }
    }
    filters
}

/// The `{{ }}` that can supply the `js:` prefix of `value`, and the code from the `:` of a literal one.
fn js_prefix(value: &str, language: Language) -> (Vec<&str>, Option<&str>) {
    let mut suppliers = Vec::new();
    // The literal text before a position.
    let mut lead = Paths::<String>::default();
    for (at, piece) in pieces(value, language) {
        match piece {
            Piece::Char(c) => {
                for text in &mut lead.states {
                    if !(text.is_empty() && is_space(c)) {
                        text.push(c);
                    }
                }
                if lead
                    .states
                    .iter()
                    .any(|text| JS_PREFIXES.contains(&text.as_str()))
                {
                    return (suppliers, Some(&value[at..]));
                }
            }
            Piece::Interpolation(tag) => {
                if lead.states.iter().any(|text| {
                    JS_PREFIXES
                        .iter()
                        .any(|prefix| prefix.starts_with(text.as_str()))
                }) {
                    suppliers.push(tag);
                }
                for text in &mut lead.states {
                    text.push_str(tag);
                }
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
    let mut paths = Paths::<Js>::default();
    for (at, piece) in pieces(code, checker.context().language()) {
        match piece {
            Piece::Interpolation(tag) => {
                let quotes = paths.states.iter().map(|js| js.quote);
                check_tag(checker, attr, tag, quotes, false);
                for js in &mut paths.states {
                    js.escaped = false;
                }
            }
            Piece::Tag(name) => paths.enter_tag(name),
            Piece::Char(_) => {
                for js in &mut paths.states {
                    js.read(&code[at..]);
                }
            }
        }
    }
}

/// Reports the `{{ }}` `tag` if its filters leave it unsafe inside any of the JavaScript strings
/// `quotes`, or, with `prefix`, where it can supply the `js:` prefix.
fn check_tag(
    checker: &Checker<'_>,
    attr: &NativeAttribute<'_>,
    tag: &str,
    quotes: impl IntoIterator<Item = Option<char>>,
    prefix: bool,
) {
    let expr = tag
        .trim_matches(['{', '}'])
        .trim_matches(['-', '+'])
        .trim_matches(is_space);
    let output = output(checker, expr);
    let violation = |quote: Option<char>| match output {
        Output::Safe => None,
        Output::EscapeJs if matches!(quote, Some('\'' | '"')) => None,
        // Its double quotes end a double-quoted attribute unless escaped,
        // and its spaces end an unquoted one.
        Output::ToJson { escaped }
            if matches!((attr.quote, escaped), (Some('\''), _) | (Some(_), true))
                && matches!(quote, None | Some('\'')) =>
        {
            None
        }
        Output::ToJson { .. } => Some(InterpolationViolation::MisplacedTojson),
        Output::EscapeJs | Output::Raw if prefix => Some(InterpolationViolation::Prefix),
        Output::EscapeJs => Some(InterpolationViolation::MisplacedEscapejs),
        Output::Raw => Some(InterpolationViolation::Unescaped),
    };
    let Some(kind) = quotes.into_iter().find_map(violation) else {
        return;
    };
    checker.report_diagnostic(
        &UnsafeJsInterpolation {
            attribute: attr.name,
            kind,
        },
        checker.source_span(tag),
    );
}

/// What a `{{ }}` writes, after each of its filters in turn.
#[derive(Clone, Copy)]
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

fn output(checker: &Checker<'_>, expr: &str) -> Output {
    if let Some(FilterExpression { var, filters }) = filter_expression(expr) {
        let start = if is_fixed_value(checker, var) {
            Output::Safe
        } else {
            Output::Raw
        };
        return filters.iter().fold(start, |output, filter| {
            let fixed_arg = filter.arg.is_none_or(|arg| is_fixed_value(checker, arg));
            apply(checker, output, filter.name, fixed_arg)
        });
    }
    // Jinja syntax that Django cannot lex, such as a conditional or `{"id": item.id}|tojson`.
    let safe = |expr: &str| matches!(output(checker, expr.trim()), Output::Safe);
    if expr.split_once(" if ").is_some_and(|(value, rest)| {
        safe(value)
            && rest
                .split_once(" else ")
                .is_none_or(|(_, other)| safe(other))
    }) {
        return Output::Safe;
    }
    let is_name = |text: &str| {
        text.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
    };
    let mut terms = split_top_level(expr, '|');
    let head = outline(terms.next().unwrap_or_default());
    let head = head.trim();
    // Jinja applies a filter to the last operand only, as in `name ~ other|tojson`.
    if !(is_name(head) || is_number(head)) {
        return Output::Raw;
    }
    terms
        .try_fold(Output::Raw, |output, filter| {
            let name = outline(filter);
            let name = name.trim();
            if !is_name(name) {
                return None;
            }
            // The arguments of a call, as in `int(default=0)`.
            let args = filter
                .split_once('(')
                .and_then(|(_, args)| args.rsplit_once(')'))
                .map_or("", |(args, _)| args);
            let fixed_arg = split_top_level(args, ',')
                .map(str::trim)
                .filter(|arg| !arg.is_empty())
                .all(|arg| {
                    let value = arg
                        .split_once('=')
                        .filter(|(key, value)| is_name(key.trim()) && !value.starts_with('='))
                        .map_or(arg, |(_, value)| value.trim());
                    is_fixed_value(checker, value)
                });
            Some(apply(checker, output, name, fixed_arg))
        })
        .unwrap_or(Output::Raw)
}

/// What `output` becomes through the filter `name`, whose arguments are constants if `fixed_arg`.
fn apply(checker: &Checker<'_>, output: Output, name: &str, fixed_arg: bool) -> Output {
    let settings = &checker.context().settings().unsafe_js_interpolation;
    match (name, output) {
        _ if settings.safe_filters.iter().any(|safe| safe == name) => Output::Safe,
        // HTML escaping, which the browser undoes before htmx reads the attribute.
        ("safe" | "escape" | "e" | "force_escape", _) => output,
        // Jinja's filters, which are a project's own code in Django.
        ("int" | "tojson" | "forceescape", _) if checker.is_django() => Output::Raw,
        // An output the data cannot choose, or a value it did not choose that stays so.
        ("length", _) | ("escapejs" | "tojson", Output::Safe) => Output::Safe,
        // The same two, through a filter whose argument can carry data.
        ("int" | "yesno", _) | ("add" | "stringformat" | "unlocalize", Output::Safe)
            if fixed_arg =>
        {
            Output::Safe
        }
        // A constant in place of an empty value.
        ("default" | "default_if_none", _) if fixed_arg => output,
        ("escapejs", _) => Output::EscapeJs,
        ("tojson", _) => Output::ToJson { escaped: false },
        ("forceescape", Output::ToJson { .. }) => Output::ToJson { escaped: true },
        _ => Output::Raw,
    }
}

/// Where a position in JavaScript is: in the string `quote`, if any, and right after a `\` if `escaped`.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Js {
    quote: Option<char>,
    escaped: bool,
}

impl Js {
    /// Moves past the character `text` starts with.
    fn read(&mut self, text: &str) {
        let Some(c) = entity_quote(text).or_else(|| text.chars().next()) else {
            return;
        };
        if mem::take(&mut self.escaped) {
            return;
        }
        match c {
            '\\' => self.escaped = true,
            _ if self.quote == Some(c) => self.quote = None,
            '\'' | '"' | '`' if self.quote.is_none() => self.quote = Some(c),
            _ => {}
        }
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

enum Piece<'s> {
    Char(char),
    /// A whole `{{ }}`, delimiters included.
    Interpolation(&'s str),
    /// The name of a `{% %}`.
    Tag(&'s str),
}

/// The characters of `text` with each `{{ }}` and `{% %}` as one piece, leaving out `{# #}`.
fn pieces(text: &str, language: Language) -> impl Iterator<Item = (usize, Piece<'_>)> {
    let mut rest = text;
    iter::from_fn(move || {
        loop {
            let at = text.len() - rest.len();
            let open = rest.get(..2);
            let end = match open {
                Some("{{") => interpolation_end(rest),
                Some("{%") => rest.find("%}"),
                Some("{#") => rest.find("#}"),
                _ => None,
            }
            // Django reads each of them within one line.
            .filter(|&end| language != Language::Django || !rest[..end].contains('\n'));
            let Some(end) = end else {
                let mut chars = rest.chars();
                let c = chars.next()?;
                rest = chars.as_str();
                return Some((at, Piece::Char(c)));
            };
            let tag;
            (tag, rest) = rest.split_at(end + 2);
            match open {
                Some("{{") => return Some((at, Piece::Interpolation(tag))),
                Some("{%") => {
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

/// The characters of a Jinja expression outside its strings and brackets, with their positions.
fn top_level(expr: &str) -> impl Iterator<Item = (usize, char)> {
    let (mut quote, mut depth) = (None, 0usize);
    expr.char_indices().filter(move |&(_, c)| {
        match c {
            _ if quote == Some(c) => quote = None,
            _ if quote.is_some() => {}
            '"' | '\'' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => return depth == 0,
        }
        false
    })
}

/// `expr` without its strings and what its brackets hold.
fn outline(expr: &str) -> String {
    top_level(expr).map(|(_, c)| c).collect()
}

/// The parts of a Jinja expression between each `sep` outside its strings and brackets.
fn split_top_level(expr: &str, sep: char) -> impl Iterator<Item = &str> {
    let mut start = 0;
    top_level(expr)
        .filter(move |&(_, c)| c == sep)
        .map(|(at, _)| at)
        .chain(iter::once(expr.len()))
        .map(move |end| {
            let part = &expr[start..end];
            start = end + sep.len_utf8();
            part
        })
}

/// Whether a user cannot pick what `var` writes: a constant, the CSRF token or a loop counter.
fn is_fixed_value(checker: &Checker<'_>, var: &str) -> bool {
    let is_constant = var.starts_with(['"', '\''])
        || var.starts_with("_(")
        || is_number(var)
        || matches!(var, "True" | "False" | "None" | "csrf_token");
    let (loop_var, counters) = if checker.is_django() {
        (
            "forloop.",
            ["counter", "counter0", "revcounter", "revcounter0"],
        )
    } else {
        ("loop.", ["index", "index0", "revindex", "revindex0"])
    };
    let is_counter = var
        .strip_prefix(loop_var)
        .is_some_and(|path| counters.contains(&path.trim_start_matches("parentloop.")));
    is_constant || is_counter
}
