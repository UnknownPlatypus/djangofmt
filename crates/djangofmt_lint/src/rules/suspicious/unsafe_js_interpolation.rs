use std::borrow::Cow;
use std::iter;

use djangofmt_syntax::dtl::{FilterExpression, filter_expression, is_number, is_space};
use markup_fmt::ast::{JinjaTag, NativeAttribute};
use markup_fmt::parser::parse_as_interpolated;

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
/// htmx evaluates `hx-on:*`, `hx-vars` and `hx-live`, and any `hx-vals`, `hx-headers`, `hx-request`
/// or `hx-confirm` value with a `js:` prefix. Data at the start of those last four can supply the
/// prefix itself. htmx 4 also evaluates a URL with that prefix, as in `hx-get="js:..."`.
///
/// Data anywhere in `hx-trigger` can add a trigger whose `[filter]` runs, and in the `hx-config` of
/// htmx 4 a `js:` URL. No escaping prevents that, so only constants and numbers are safe there.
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
    /// The data is in a list of settings, so it can add one that runs.
    Setting,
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
            InterpolationViolation::Setting => {
                format!("Interpolated data can add code to `{attribute}`").into()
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
                InterpolationViolation::Prefix => "Start the value with literal text",
                InterpolationViolation::Setting => {
                    "Write only constants, and read data from a `data-*` attribute in a filter"
                }
            }
            .into(),
        )
    }
}

/// The prefixes that make htmx evaluate a value, which it matches case-sensitively.
const JS_PREFIXES: [&str; 2] = ["js:", "javascript:"];

/// The caller guarantees `attr` is outside a Jinja `{% raw %}` body.
pub fn check<'a>(checker: &Checker<'a>, attr: &NativeAttribute<'a>) {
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
fn check_htmx<'a>(checker: &Checker<'a>, attr: &NativeAttribute<'a>, name: &str) {
    let Some((value, _)) = attr.value.filter(|(value, _)| value.contains("{{")) else {
        return;
    };
    let name = name.to_ascii_lowercase();
    // Up to an event, as in `hx-on:click` or `hx-on-click`,
    // or an htmx 4 suffix such as `:inherited`.
    let base_name = name.split([':', '-']).next();
    // Where the scan can be, for each path through the `{% if %}`s so far.
    let mut places = match base_name {
        Some("trigger" | "config") => vec![Place::Setting],
        Some("on" | "vars" | "live") => vec![Place::Code(None)],
        Some("vals" | "headers" | "request" | "confirm") => JS_PREFIXES.map(Place::Lead).to_vec(),
        // Data starts most URLs, so only a literal prefix makes one code.
        Some("action" | "get" | "post" | "put" | "patch" | "delete" | "query")
            if JS_PREFIXES.iter().any(|prefix| value.starts_with(prefix)) =>
        {
            vec![Place::Code(None)]
        }
        _ => return,
    };
    let mut open = Vec::new();
    for piece in pieces(checker, value) {
        match piece {
            Piece::Char(c) => places.retain_mut(|place| place.read(c)),
            Piece::Interpolation(tag) => {
                check_tag(checker, attr, tag, &places);
                places.retain(|place| !matches!(place, Place::Lead(_)));
            }
            Piece::Tag(name) => enter_tag(name, &mut places, &mut open),
            Piece::Comment => {}
        }
        // Not code on any path, as in a JSON value.
        if places.is_empty() && open.is_empty() {
            return;
        }
    }
}

/// What a position in a value is part of.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    /// A list of settings, one of which can hold code.
    Setting,
    /// The start of a value that is code after a `js:` prefix, with what is left of the prefix.
    Lead(&'static str),
    /// JavaScript, with the quote of the string it is in, if any.
    // shortcut: comments, regex literals and `${}` nesting are read as plain code,
    // upgrade to a JavaScript lexer if one of them misreports on a real template.
    Code(Option<char>),
}

impl Place {
    /// Moves past `c`, or returns `false` if the value is not code.
    fn read(&mut self, c: char) -> bool {
        match self {
            Self::Code(quote) if *quote == Some(c) => *quote = None,
            Self::Code(quote @ None) if matches!(c, '\'' | '"' | '`') => *quote = Some(c),
            Self::Setting | Self::Code(_) => {}
            Self::Lead(prefix) if JS_PREFIXES.contains(prefix) && is_space(c) => {}
            Self::Lead(prefix) => match prefix.strip_prefix(c) {
                Some("") => *self = Self::Code(None),
                Some(rest) => *prefix = rest,
                None => return false,
            },
        }
        true
    }
}

/// An `{% if %}` that has not ended yet.
struct Branches {
    before: Vec<Place>,
    /// Where its finished branches end.
    ends: Vec<Place>,
    has_else: bool,
}

/// Moves `places` past the tag `name`, to cover each path through the `{% if %}`s in `open`.
fn enter_tag(name: &str, places: &mut Vec<Place>, open: &mut Vec<Branches>) {
    match name {
        "if" => open.push(Branches {
            before: places.clone(),
            ends: Vec::new(),
            has_else: false,
        }),
        "elif" | "else" => {
            if let Some(branches) = open.last_mut() {
                branches.ends.append(places);
                places.clone_from(&branches.before);
                branches.has_else = name == "else";
            }
        }
        "endif" => {
            if let Some(branches) = open.pop() {
                places.extend(branches.ends);
                // Without an `{% else %}`, no branch may run.
                if !branches.has_else {
                    places.extend(branches.before);
                }
                places.sort_unstable();
                places.dedup();
            }
        }
        _ => {}
    }
}

/// Reports the `{{ }}` `tag` if its filters leave it unsafe in any of `places`.
fn check_tag(checker: &Checker<'_>, attr: &NativeAttribute<'_>, tag: &str, places: &[Place]) {
    let expr = tag
        .trim_matches(['{', '}'])
        .trim_matches(['-', '+'])
        .trim_matches(is_space);
    let output = output(checker, expr);
    let violation = |place: &Place| match (output, place) {
        (Output::Safe, _) | (Output::EscapeJs, Place::Code(Some('\'' | '"'))) => None,
        (_, Place::Setting) => Some(InterpolationViolation::Setting),
        // Its double quotes end a double-quoted attribute unless escaped,
        // and its spaces end an unquoted one.
        (Output::ToJson { escaped }, Place::Lead(_) | Place::Code(None | Some('\'')))
            if attr.quote.is_some_and(|quote| escaped || quote == '\'') =>
        {
            None
        }
        (Output::ToJson { .. }, _) => Some(InterpolationViolation::MisplacedTojson),
        (_, Place::Lead(_)) => Some(InterpolationViolation::Prefix),
        (Output::EscapeJs, _) => Some(InterpolationViolation::MisplacedEscapejs),
        (Output::Raw, _) => Some(InterpolationViolation::Unescaped),
    };
    if let Some(kind) = places.iter().find_map(violation) {
        checker.report_diagnostic(
            &UnsafeJsInterpolation {
                attribute: attr.name,
                kind,
            },
            checker.source_span(tag),
        );
    }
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
            apply(checker, output, filter.name, filter.arg.as_slice())
        });
    }
    // Jinja syntax that Django cannot lex, such as a conditional or `{"id": item.id}|tojson`.
    if let Some((value, rest)) = split_once_top_level(expr, " if ") {
        let other = split_once_top_level(rest, " else ").map(|(_, other)| other);
        let is_fixed = is_safe(checker, value) && other.is_none_or(|other| is_safe(checker, other));
        return if is_fixed { Output::Safe } else { Output::Raw };
    }
    let is_name = |text: &str| {
        text.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
    };
    let mut is_top_level = top_level();
    let outline: String = expr.chars().filter(|&c| is_top_level(c)).collect();
    // Jinja applies a filter to the last operand only, as in `name ~ other|tojson`.
    if !outline
        .split('|')
        .map(str::trim)
        .all(|term| is_name(term) || is_number(term))
    {
        return Output::Raw;
    }
    split_top_level(expr, '|')
        .skip(1)
        .fold(Output::Raw, |output, filter| {
            // The arguments of a call, as in `int(default=0)`.
            let (name, args) = filter.split_once('(').unwrap_or((filter, ""));
            let args = args.rsplit_once(')').map_or("", |(args, _)| args);
            let args: Vec<_> = split_top_level(args, ',')
                .filter(|arg| !arg.trim().is_empty())
                .map(|arg| {
                    arg.split_once('=')
                        .filter(|(key, _)| is_name(key.trim()))
                        .map_or(arg, |(_, value)| value)
                })
                .collect();
            apply(checker, output, name.trim(), &args)
        })
}

fn is_safe(checker: &Checker<'_>, expr: &str) -> bool {
    matches!(output(checker, expr.trim()), Output::Safe)
}

/// What `output` becomes through the filter `name` called with `args`.
fn apply(checker: &Checker<'_>, output: Output, name: &str, args: &[&str]) -> Output {
    let settings = &checker.context().settings().unsafe_js_interpolation;
    // Data in an argument can end up in what the filter writes.
    let fixed_args = args.iter().all(|arg| is_safe(checker, arg));
    match (name, output) {
        _ if settings.safe_filters.iter().any(|safe| safe == name) => Output::Safe,
        // HTML escaping, which the browser undoes before htmx reads the attribute.
        ("safe" | "escape" | "e" | "force_escape", _) => output,
        // Jinja's filters, which are a project's own code in Django.
        ("int" | "tojson" | "forceescape", _) if checker.is_django() => Output::Raw,
        // It writes nothing for a value it cannot add a number to.
        ("add", _) if matches!(args, [arg] if is_number(arg)) => Output::Safe,
        // An output the data cannot choose, or a value it did not choose that stays so.
        ("length" | "int" | "yesno", _)
        | ("add" | "stringformat" | "unlocalize" | "escapejs" | "tojson", Output::Safe)
            if fixed_args =>
        {
            Output::Safe
        }
        // A constant in place of an empty value.
        ("default" | "default_if_none", _) if fixed_args => output,
        ("escapejs", _) => Output::EscapeJs,
        ("tojson", _) => Output::ToJson { escaped: false },
        ("forceescape", Output::ToJson { .. }) => Output::ToJson { escaped: true },
        _ => Output::Raw,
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

enum Piece<'a> {
    /// A character, or the quote an HTML entity spells.
    Char(char),
    /// A whole `{{ }}`, delimiters included.
    Interpolation(&'a str),
    /// The name of a `{% %}`.
    Tag(&'a str),
    Comment,
}

/// Splits an attribute value around its template syntax, leaving out what a `\` escapes.
fn pieces<'a>(checker: &Checker<'a>, mut rest: &'a str) -> impl Iterator<Item = Piece<'a>> {
    iter::from_fn(move || {
        let text = rest;
        let open = text.get(..2);
        let end = match open {
            Some("{{") => interpolation_end(checker, text),
            Some("{%") => text.find("%}"),
            Some("{#") => text.find("#}"),
            _ => None,
        }
        // Django reads each of them within one line.
        .filter(|&end| !checker.is_django() || !text[..end].contains('\n'));
        let Some(end) = end else {
            let mut chars = text.chars();
            let c = chars.next()?;
            if c == '\\' && !chars.as_str().starts_with('{') {
                chars.next();
            }
            rest = chars.as_str();
            return Some(Piece::Char(entity_quote(text).unwrap_or(c)));
        };
        let tag;
        (tag, rest) = text.split_at(end + 2);
        Some(match open {
            Some("{{") => Piece::Interpolation(tag),
            Some("{%") => {
                let content = tag.get(2..end).unwrap_or_default();
                Piece::Tag(checker.tag_name(&JinjaTag { content, start: 0 }))
            }
            _ => Piece::Comment,
        })
    })
}

/// Where the `}}` closing the `{{ }}` at the start of `text` is, past those of a Jinja dict.
fn interpolation_end(checker: &Checker<'_>, text: &str) -> Option<usize> {
    let (_, interpolations) = parse_as_interpolated(text, 0, checker.context().language(), true);
    interpolations
        .first()
        .map(|(expr, start)| start + expr.len())
        .or_else(|| text.find("}}"))
}

/// Tells for each character of a Jinja expression, in order, if it is outside strings and brackets.
fn top_level() -> impl FnMut(char) -> bool {
    let (mut quote, mut depth) = (None, 0usize);
    move |c| {
        match c {
            _ if quote == Some(c) => quote = None,
            _ if quote.is_some() => {}
            '"' | '\'' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => return depth == 0,
        }
        false
    }
}

/// The parts of a Jinja expression between each `sep` outside its strings and brackets.
fn split_top_level(expr: &str, sep: char) -> impl Iterator<Item = &str> {
    let mut is_top_level = top_level();
    expr.split(move |c| is_top_level(c) && c == sep)
}

/// The parts of a Jinja expression around the first `word` outside its strings and brackets.
fn split_once_top_level<'s>(expr: &'s str, word: &str) -> Option<(&'s str, &'s str)> {
    let mut is_top_level = top_level();
    let (at, _) = expr
        .char_indices()
        .find(|&(at, c)| is_top_level(c) && expr[at..].starts_with(word))?;
    Some((&expr[..at], &expr[at + word.len()..]))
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
