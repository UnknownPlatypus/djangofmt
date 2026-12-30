use std::borrow::Cow;

use djangofmt_syntax::dtl::{bits, filter_expression, is_space};
use djangofmt_syntax::{IgnoreDirective, strip_bom};
use markup_fmt::ast::{
    Comment, Element, JinjaComment, JinjaTag, NativeAttribute, Node, NodeKind, Root,
};

use crate::Checker;
use crate::django_version::DjangoVersion;
use crate::fix::{Edit, Fix, FixAvailability};
use crate::html_spec::is_keyword;
use crate::registry::{Rule, RuleCategory};
use crate::rules::helpers::{contains_interpolation, native_attrs};
use crate::violation::{Violation, ViolationMetadata, derive_message_formats};

/// ## What it does
/// Checks for text that is not marked for translation, in the page and in attributes such as `alt`.
///
/// ## Why is this bad?
/// `makemessages` only collects the strings inside `{% translate %}` and `{% blocktranslate %}`, so
/// any other text stays in the source language for every locale.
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
/// This rule's fix is marked as unsafe: it changes the strings `makemessages` extracts, joins the
/// lines of a text, and wraps a sentence that markup splits piece by piece, which translates poorly.
///
/// Below Django 3.1, the fix writes `{% trans %}` and `{% blocktrans %}`, the only names it knows.
///
/// ## Options
/// - `lint.target-version`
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
    /// A plural, whose two forms only the author can write.
    BlocktranslateCount,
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
                TranslationTag::BlocktranslateCount => {
                    "Wrap both forms in `{% blocktranslate count %}` with `{% plural %}`"
                }
            }
            .into(),
        )
    }

    fn fix_title(&self) -> Option<&'static str> {
        match self.tag {
            TranslationTag::Translate => Some("Wrap in `{% translate %}`"),
            TranslationTag::Blocktranslate => Some("Wrap in `{% blocktranslate %}`"),
            TranslationTag::BlocktranslateCount => None,
        }
    }
}

/// Attributes whose value is shown or read out to the user, on any element.
const TRANSLATABLE_ATTRS: &[&str] = &["alt", "title", "placeholder", "aria-label"];

/// `<input type>` values whose `value` is the label of the button.
const BUTTON_INPUT_TYPES: &[&str] = &["submit", "button", "reset"];

/// Elements whose text is code rather than copy.
pub fn is_code_element(tag_name: &str) -> bool {
    is_keyword(&["code", "kbd", "samp", "var"], tag_name)
}

/// Whether two siblings belong to one sentence, which a single tag must hold.
pub const fn is_same_sentence(left: &Node<'_>, right: &Node<'_>) -> bool {
    is_sentence_part(left) && is_sentence_part(right)
}

const fn is_sentence_part(node: &Node<'_>) -> bool {
    matches!(
        node.kind,
        NodeKind::Text(_) | NodeKind::JinjaInterpolation(_)
    )
}

/// Checks siblings that [`is_same_sentence`] keeps together.
pub fn check_text(checker: &Checker<'_>, sentence: &[Node<'_>]) {
    if sentence
        .iter()
        .any(|node| matches!(&node.kind, NodeKind::Text(text) if has_letter(text.raw)))
    {
        report_text(checker, sentence);
    }
}

#[cold]
fn report_text(checker: &Checker<'_>, sentence: &[Node<'_>]) {
    let (Some(first), Some(last)) = (sentence.first(), sentence.last()) else {
        return;
    };
    let source = checker.context().source();
    let text = source[checker.source_offset(first.raw)..checker.source_end(last.raw)].trim();
    // A filter such as `linebreaksbr` gives the line breaks a meaning, which the fix would lose.
    let (tag, content) = if checker.in_filter() && text.contains('\n') {
        (TranslationTag::Blocktranslate, None)
    } else {
        wrap_sentence(sentence, translate_name(checker))
    };
    report(checker, text, tag, content);
}

/// The caller guarantees the attribute sits where a tag can be added.
pub fn check_attr(checker: &Checker<'_>, attr: &NativeAttribute<'_>, element: &Element<'_>) {
    if let Some((value, _)) = attr.value
        && is_translatable_attr(attr.name, element)
        && !contains_interpolation(value)
        && has_letter(value)
    {
        report_attr(checker, value, attr.quote);
    }
}

#[cold]
fn report_attr(checker: &Checker<'_>, value: &str, quote: Option<char>) {
    let Some(quote) = quote else {
        return report(checker, value, TranslationTag::Translate, None);
    };
    // The quote of the attribute never occurs in its value, so it is the fallback.
    let (quote, other) = if quote == '"' {
        ("\"", "'")
    } else {
        ("'", "\"")
    };
    let name = translate_name(checker);
    let content = translate_tag(name, value, other).or_else(|| translate_tag(name, value, quote));
    let tag = if content.is_some() {
        TranslationTag::Translate
    } else {
        TranslationTag::Blocktranslate
    };
    report(checker, value, tag, content);
}

fn report(checker: &Checker<'_>, text: &str, tag: TranslationTag, content: Option<String>) {
    let span = checker.source_span(text);
    let mut guard = checker.report_diagnostic(&UntranslatedText { tag }, span);
    let load = checker.i18n_load();
    if let Some(content) = content
        // Text ahead of `extends` cannot hold a tag, which Django would reject there.
        && load.is_none_or(|load| load.start() <= checker.source_offset(text))
    {
        guard.set_fix(Fix::unsafe_edits(
            Edit::replacement(content, span),
            load.cloned(),
        ));
    }
}

/// Django only knows `translate` and `blocktranslate` since 3.1.
fn translate_name(checker: &Checker<'_>) -> &'static str {
    if checker
        .target_version()
        .is_some_and(|version| version < DjangoVersion::new(3, 1))
    {
        "trans"
    } else {
        "translate"
    }
}

/// Whether a `load` tag loads every tag of `i18n`, which `{% load translate from i18n %}` does not.
#[cold]
pub fn loads_i18n(tag: &JinjaTag<'_>) -> bool {
    tag.content.contains("i18n")
        && match bits(tag.content)[..] {
            // Django reads this form only from four bits on.
            [_, _, .., "from", _] => false,
            ref bits => bits.contains(&"i18n"),
        }
}

/// The edit loading `i18n` below the tags that open the file, ahead of any text a fix can wrap.
#[cold]
pub fn load_i18n_edit<'a>(checker: &Checker<'a>, root: &Root<'a>) -> Edit {
    // Django wants `extends` ahead of any other tag, but lets text come before it.
    let head = root
        .children
        .iter()
        .position(|node| match &node.kind {
            NodeKind::JinjaTag(tag) => checker.tag_name(tag) == "extends",
            _ => false,
        })
        .unwrap_or_default();
    let mut anchor = None;
    let nodes = root.children[head..]
        .iter()
        .filter(|node| !strip_bom(node.raw).trim().is_empty());
    for (index, node) in nodes.enumerate() {
        match &node.kind {
            NodeKind::FrontMatter(_) => anchor = Some(node),
            // A `file-ignore[...]` only works as the first comment of the file,
            // and an `ignore[...]` only right above its target.
            NodeKind::Comment(Comment { raw }) | NodeKind::JinjaComment(JinjaComment { raw }) => {
                if index == 0
                    && !matches!(
                        IgnoreDirective::parse(raw),
                        Some(IgnoreDirective::Ignore(_))
                    )
                {
                    anchor = Some(node);
                }
            }
            NodeKind::JinjaTag(tag) if matches!(checker.tag_name(tag), "extends" | "load") => {
                anchor = Some(node);
            }
            _ => break,
        }
    }
    anchor.map_or_else(
        || {
            let top = checker.source_offset(strip_bom(checker.context().source()));
            Edit::insertion("{% load i18n %}\n", top)
        },
        |node| Edit::insertion("\n{% load i18n %}", checker.source_end(node.raw)),
    )
}

/// The tag for a sentence, along with the wrapped sentence when the fix can write it.
fn wrap_sentence(sentence: &[Node<'_>], name: &str) -> (TranslationTag, Option<String>) {
    let mut raw = String::new();
    let mut bindings = Vec::new();
    for node in sentence {
        let NodeKind::JinjaInterpolation(interpolation) = &node.kind else {
            raw.push_str(node.raw);
            continue;
        };
        let Some(expression) = filter_expression(interpolation.expr.trim_matches(is_space)) else {
            return (TranslationTag::Blocktranslate, None);
        };
        if expression
            .filters
            .iter()
            .any(|filter| filter.name == "pluralize")
        {
            return (TranslationTag::BlocktranslateCount, None);
        }
        let Some(variable) = bind(expression.to_string(), &mut bindings) else {
            return (TranslationTag::Blocktranslate, None);
        };
        raw.extend(["{{ ", &variable, " }}"]);
    }
    // HTML collapses ASCII whitespace only: a no-break space is part of the text.
    let mut body = String::with_capacity(raw.len());
    for word in raw.trim().split_ascii_whitespace() {
        if !body.is_empty() {
            body.push(' ');
        }
        body.push_str(word);
    }
    if bindings.is_empty()
        && let Some(tag) =
            translate_tag(name, &body, "\"").or_else(|| translate_tag(name, &body, "'"))
    {
        return (TranslationTag::Translate, Some(tag));
    }
    let mut block = format!("{{% block{name} trimmed");
    if !bindings.is_empty() {
        block.push_str(" with");
    }
    for (variable, expr) in &bindings {
        block.extend([" ", variable, "=", expr]);
    }
    block.extend([" %}", &body, "{% endblock", name, " %}"]);
    (TranslationTag::Blocktranslate, Some(block))
}

/// Binds `expr` in the `with` of a `{% blocktranslate %}`, under the last segment of its path.
/// A bare variable is bound too: read from the body, it would print a callable without calling it.
fn bind(expr: String, bindings: &mut Vec<(String, String)>) -> Option<String> {
    if let Some((name, _)) = bindings.iter().find(|(_, bound)| *bound == expr) {
        return Some(name.clone());
    }
    let base = expr.split('|').next()?.rsplit('.').next()?;
    if !base.starts_with(|c: char| c.is_ascii_alphabetic())
        || !base.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        // A tag ends at the first `%}`, even in a string.
        || expr.contains("%}")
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

/// `{% translate %}` around `text`, unless its string cannot hold it.
/// A tag ends at the first newline or `%}`, and a backslash starts an escape.
fn translate_tag(name: &str, text: &str, quote: &str) -> Option<String> {
    (!text.contains(['\n', '\\']) && !text.contains(quote) && !text.contains("%}"))
        .then(|| ["{% ", name, " ", quote, text, quote, " %}"].concat())
}

fn is_translatable_attr(name: &str, element: &Element<'_>) -> bool {
    is_keyword(TRANSLATABLE_ATTRS, name)
        || (name.eq_ignore_ascii_case("value")
            && element.tag_name.eq_ignore_ascii_case("input")
            && is_button_input(element))
}

/// Whether every branch of a conditional `type` makes the `<input>` a button.
fn is_button_input(element: &Element<'_>) -> bool {
    native_attrs(&element.attrs)
        .filter(|attr| attr.name.eq_ignore_ascii_case("type"))
        .map(|attr| {
            attr.value
                .is_some_and(|(value, _)| is_keyword(BUTTON_INPUT_TYPES, value))
        })
        .reduce(|all, button| all && button)
        .unwrap_or_default()
}

/// Whether `text` has a letter outside its character references (`&nbsp;`, `&#xAB;`).
fn has_letter(text: &str) -> bool {
    // Most texts are only indentation.
    let mut rest = text.trim_ascii_start();
    while let Some(pos) = rest.find(|c: char| c.is_alphabetic() || c == '&') {
        let Some(after_amp) = rest[pos..].strip_prefix('&') else {
            return true;
        };
        let reference = after_amp
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '#'))
            .filter(|&end| after_amp[end..].starts_with(';'));
        rest = &after_amp[reference.unwrap_or_default()..];
    }
    false
}
