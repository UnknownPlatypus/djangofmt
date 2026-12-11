use std::borrow::Cow;

use djangofmt_syntax::dtl::{self, filter_expression, is_space};
use markup_fmt::ast::{Element, NativeAttribute, Node, NodeKind, Root};

use crate::Checker;
use crate::fix::{Edit, Fix, FixAvailability};
use crate::registry::{Rule, RuleCategory};
use crate::rules::helpers::{contains_interpolation, native_attrs};
use crate::violation::{Violation, ViolationMetadata, derive_message_formats};

/// ## What it does
/// Checks for text that is not marked for translation.
///
/// ## Why is this bad?
/// `makemessages` only collects the strings inside `{% translate %}` and `{% blocktranslate %}`,
/// so any other text stays in the source language for every locale.
///
/// The rule reads the text of the page and the `alt`, `title`, `placeholder` and `aria-label`
/// attributes, along with the `value` of a submit, button or reset `<input>`. It skips text
/// without a letter, the content of `<script>`, `<style>`, `<pre>`, `<textarea>` and code elements
/// such as `<code>`, and attribute values holding template syntax.
///
/// ## Example
/// ```html
/// <h1>Welcome</h1>
/// <p>Hello {{ user.name }}, you have mail.</p>
/// ```
///
/// Use instead:
/// ```html
/// {% load i18n %}
/// <h1>{% translate "Welcome" %}</h1>
/// <p>
///     {% blocktranslate trimmed with name=user.name %}
///         Hello {{ name }}, you have mail.
///     {% endblocktranslate %}
/// </p>
/// ```
///
/// ## Fix safety
/// This rule's fix is marked as unsafe: it changes the strings `makemessages` extracts, and a
/// sentence that markup splits is wrapped piece by piece, which translates poorly.
///
/// ## References
/// - [Django documentation: Translation in templates](https://docs.djangoproject.com/en/stable/topics/i18n/translation/#internationalization-in-template-code)
#[derive(Debug, PartialEq, Eq, ViolationMetadata)]
#[violation_metadata(preview_since = "NEXT_DJANGOFMT_VERSION")]
pub struct UntranslatedText {
    pub tag: TranslationTag,
}

/// The tag that can hold the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranslationTag {
    Translate,
    Blocktranslate,
}

impl Violation for UntranslatedText {
    const RULE: Rule = Rule::UntranslatedText;
    const CATEGORY: RuleCategory = RuleCategory::Pedantic;
    const FIX_AVAILABILITY: FixAvailability = FixAvailability::Sometimes;

    #[derive_message_formats]
    fn message(&self) -> Cow<'static, str> {
        "Text is not marked for translation".into()
    }

    fn help(&self) -> Option<Cow<'static, str>> {
        Some(
            match self.tag {
                TranslationTag::Translate => "Wrap it in `{% translate %}`",
                TranslationTag::Blocktranslate => "Wrap it in `{% blocktranslate %}`",
            }
            .into(),
        )
    }

    fn fix_title(&self) -> Option<&'static str> {
        Some(match self.tag {
            TranslationTag::Translate => "Wrap in `{% translate %}`",
            TranslationTag::Blocktranslate => "Wrap in `{% blocktranslate %}`",
        })
    }
}

/// Attributes whose value is shown or read out to the user, on any element.
const TRANSLATABLE_ATTRS: [&str; 4] = ["alt", "title", "placeholder", "aria-label"];

/// `<input type>` values whose `value` is the label of the button.
const BUTTON_INPUT_TYPES: [&str; 3] = ["submit", "button", "reset"];

/// Elements whose text is code rather than copy.
pub fn is_code_element(tag_name: &str) -> bool {
    ["code", "kbd", "samp", "var"]
        .iter()
        .any(|tag| tag_name.eq_ignore_ascii_case(tag))
}

/// Checks the run of text and `{{ }}` nodes at the start of `siblings`, and returns its length:
/// the run is one sentence, which a single tag must hold.
pub fn check_text(checker: &Checker<'_>, siblings: &[Node<'_>]) -> usize {
    let len = siblings
        .iter()
        .take_while(|node| {
            matches!(
                node.kind,
                NodeKind::Text(_) | NodeKind::JinjaInterpolation(_)
            )
        })
        .count();
    let run = &siblings[..len];
    if run
        .iter()
        .any(|node| matches!(&node.kind, NodeKind::Text(text) if has_letter(text.raw)))
    {
        report_text(checker, run);
    }
    len
}

#[cold]
fn report_text(checker: &Checker<'_>, run: &[Node<'_>]) {
    let (Some(first), Some(last)) = (run.first(), run.last()) else {
        return;
    };
    let text =
        &checker.context().source()[checker.source_offset(first.raw)..checker.source_end(last.raw)];
    let (tag, content) = wrap_text(run);
    report(checker, text.trim(), tag, content);
}

/// The caller guarantees the attribute sits where a tag can be added.
pub fn check_attr(checker: &Checker<'_>, attr: &NativeAttribute<'_>, element: &Element<'_>) {
    let NativeAttribute {
        name,
        value: Some((value, _)),
        quote,
    } = attr
    else {
        return;
    };
    if !is_translatable_attr(name, element) || contains_interpolation(value) || !has_letter(value) {
        return;
    }
    // The quote of the attribute never occurs in its value, so it is the fallback.
    let content = quote.and_then(|quote| {
        let other = if quote == '"' { '\'' } else { '"' };
        translate_tag(value, other).or_else(|| translate_tag(value, quote))
    });
    report(checker, value, TranslationTag::Translate, content);
}

fn report(checker: &Checker<'_>, text: &str, tag: TranslationTag, content: Option<String>) {
    let span = checker.source_span(text);
    let mut guard = checker.report_diagnostic(&UntranslatedText { tag }, span);
    if let Some(content) = content {
        guard.set_fix(Fix::unsafe_edits(
            Edit::replacement(content, span),
            checker.i18n_load(),
        ));
    }
}

/// The edit loading `i18n` ahead of every tag that needs it: with the leading `{% load %}` tags,
/// else right after `{% extends %}`, which Django wants first, else at the top.
pub fn load_i18n_edit(checker: &Checker<'_>, root: &Root<'_>) -> Edit {
    let is_tag = |node: &Node<'_>, name| matches!(&node.kind, NodeKind::JinjaTag(tag) if dtl::tag_name(tag.content) == name);
    let mut nodes = root
        .children
        .iter()
        .filter(|node| match &node.kind {
            NodeKind::Text(text) => !text.raw.trim().is_empty(),
            NodeKind::Comment(_) | NodeKind::JinjaComment(_) => false,
            _ => true,
        })
        .peekable();
    let extends = nodes.next_if(|node| is_tag(node, "extends"));
    if let Some(load) = nodes.next_if(|node| is_tag(node, "load")) {
        return Edit::insertion("{% load i18n %}\n", checker.source_offset(load.raw));
    }
    extends.map_or_else(
        || Edit::insertion("{% load i18n %}\n", 0),
        |extends| Edit::insertion("\n{% load i18n %}", checker.source_end(extends.raw)),
    )
}

/// The tag for a run and the run wrapped in it, [`None`] when a `{{ }}` has no usable name.
fn wrap_text(run: &[Node<'_>]) -> (TranslationTag, Option<String>) {
    let mut body = String::new();
    let mut bindings = Vec::new();
    for node in run {
        if let NodeKind::JinjaInterpolation(interpolation) = &node.kind {
            let Some(name) = placeholder(interpolation.expr, &mut bindings) else {
                return (TranslationTag::Blocktranslate, None);
            };
            body.push_str("{{ ");
            body.push_str(&name);
            body.push_str(" }}");
        } else {
            body.push_str(node.raw);
        }
    }
    // HTML collapses whitespace, and a tag cannot span lines.
    let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if bindings.is_empty()
        && let Some(tag) = translate_tag(&body, '"').or_else(|| translate_tag(&body, '\''))
    {
        return (TranslationTag::Translate, Some(tag));
    }
    let mut block = String::from("{% blocktranslate trimmed");
    let mut bound = bindings
        .iter()
        .filter(|(name, expr)| name != expr)
        .peekable();
    if bound.peek().is_some() {
        block.push_str(" with");
    }
    for (name, expr) in bound {
        block.extend([" ", name, "=", expr]);
    }
    block.extend([" %}", &body, "{% endblocktranslate %}"]);
    (TranslationTag::Blocktranslate, Some(block))
}

/// The name `{% blocktranslate %}` reads `expr` under, recorded in `bindings` next to the
/// expression. The block only takes bare variables, so any other expression goes through `with`
/// under the last segment of its lookup path.
fn placeholder(expr: &str, bindings: &mut Vec<(String, String)>) -> Option<String> {
    let expr = filter_expression(expr.trim_matches(is_space))?.to_string();
    if let Some((name, _)) = bindings.iter().find(|(_, bound)| *bound == expr) {
        return Some(name.clone());
    }
    let base = expr.split('|').next()?.rsplit('.').next()?;
    if !base.starts_with(|c: char| c.is_ascii_alphabetic())
        || !base.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }
    let name = (1..=bindings.len() + 1)
        .map(|n| {
            if n == 1 {
                base.to_owned()
            } else {
                format!("{base}_{n}")
            }
        })
        .find(|name| bindings.iter().all(|(taken, _)| taken != name))?;
    bindings.push((name.clone(), expr));
    Some(name)
}

/// `{% translate %}` around `text`, unless its string cannot hold it: a tag ends at the first
/// newline or `%}`, and a backslash starts an escape.
fn translate_tag(text: &str, quote: char) -> Option<String> {
    (!text.contains(['\n', '\\', quote]) && !text.contains("%}"))
        .then(|| format!("{{% translate {quote}{text}{quote} %}}"))
}

fn is_translatable_attr(name: &str, element: &Element<'_>) -> bool {
    TRANSLATABLE_ATTRS
        .iter()
        .any(|attr| name.eq_ignore_ascii_case(attr))
        || (name.eq_ignore_ascii_case("value")
            && element.tag_name.eq_ignore_ascii_case("input")
            && native_attrs(&element.attrs).any(|attr| {
                attr.name.eq_ignore_ascii_case("type")
                    && attr.value.is_some_and(|(value, _)| {
                        BUTTON_INPUT_TYPES
                            .iter()
                            .any(|ty| value.eq_ignore_ascii_case(ty))
                    })
            }))
}

/// Whether `text` has a letter outside its character references (`&nbsp;`, `&#xAB;`).
fn has_letter(text: &str) -> bool {
    let mut rest = text;
    while let Some(pos) = rest.find(|c: char| c.is_alphabetic() || c == '&') {
        let Some(after_amp) = rest[pos..].strip_prefix('&') else {
            return true;
        };
        let reference = after_amp
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '#'))
            .filter(|&end| end > 0 && after_amp[end..].starts_with(';'));
        rest = reference.map_or(after_amp, |end| &after_amp[end + 1..]);
    }
    false
}
