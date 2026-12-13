use std::borrow::Cow;

use markup_fmt::ast::{Element, Node, NodeKind};

use crate::Checker;
use crate::registry::{Rule, RuleCategory};
use crate::violation::{Violation, ViolationMetadata, derive_message_formats};

/// ## What it does
/// Checks for non-void elements with no attributes whose open and close tags wrap no content.
///
/// ## Why is this bad?
/// A bare `<tag></tag>` pair renders nothing, so it is often leftover scaffolding or a typo.
///
/// The HTML specification recommends, "as a general rule," that such elements contain at least one
/// node of palpable content. That is explicitly *not* a hard requirement — an element may be empty
/// legitimately "when it is used as a placeholder which will later be filled in by a script,
/// or when the element is part of a template".
///
/// ## Example
/// ```html
/// <div>Welcome<span></span></div>
/// ```
///
/// Use instead:
/// ```html
/// <div>Welcome</div>
/// ```
///
/// ## References
/// - [HTML spec: void elements](https://html.spec.whatwg.org/multipage/syntax.html#void-elements)
/// - [HTML spec: palpable content](https://html.spec.whatwg.org/multipage/dom.html#palpable-content)
#[derive(Debug, PartialEq, Eq, ViolationMetadata)]
#[violation_metadata(stable_since = "1.0.0")]
pub struct EmptyTagPair {
    pub tag: String,
}

impl Violation for EmptyTagPair {
    const RULE: Rule = Rule::EmptyTagPair;
    const CATEGORY: RuleCategory = RuleCategory::Pedantic;

    #[derive_message_formats]
    fn message(&self) -> Cow<'static, str> {
        format!("Empty `<{}>` tag pair", self.tag).into()
    }

    fn help(&self) -> Option<Cow<'static, str>> {
        Some("Remove the empty tag pair or add content".into())
    }
}

// Tags whose empty form is legitimate rather than suspicious, aligned with djlint's `H020`.
const TABLE_AND_LIST_STRUCTURE: &[&str] = &[
    "td", "th", "tr", "li", "dt", "dd", "tbody", "thead", "tfoot", "colgroup", "optgroup",
];
const FORM_CONTROLS: &[&str] = &["textarea", "select", "output", "option"];
const FILLED_AT_RUNTIME: &[&str] = &[
    "canvas", "template", "noscript", "iframe", "video", "audio", "object", "picture", "slot",
];
const SVG_CONTAINERS: &[&str] = &[
    "svg", "g", "defs", "mask", "marker", "symbol", "pattern", "clipPath",
];
const TEMPLATE_SKELETON: &[&str] = &["body", "head"];
const WHITESPACE_SIGNIFICANT: &[&str] = &["pre"];

/// A hyphen marks a custom element (`<my-widget>`).
/// See <https://html.spec.whatwg.org/multipage/custom-elements.html#valid-custom-element-name>.
fn is_excluded_tag(tag: &str) -> bool {
    tag.contains('-')
        || [
            TABLE_AND_LIST_STRUCTURE,
            FORM_CONTROLS,
            FILLED_AT_RUNTIME,
            SVG_CONTAINERS,
            TEMPLATE_SKELETON,
            WHITESPACE_SIGNIFICANT,
        ]
        .into_iter()
        .flatten()
        .any(|excluded| tag.eq_ignore_ascii_case(excluded))
}

/// Returns `true` when `children` is either empty or contains only whitespace-only text nodes.
/// Only ASCII whitespace counts: a non-breaking space is rendered content, like `&nbsp;`.
fn has_only_whitespace(children: &[Node<'_>]) -> bool {
    children.iter().all(|child| match &child.kind {
        NodeKind::Text(text) => text.raw.chars().all(|c| c.is_ascii_whitespace()),
        _ => false,
    })
}

pub fn check(checker: &Checker<'_>, element: &Element<'_>) {
    if element.void_element
        || element.self_closing
        || !element.attrs.is_empty()
        || is_excluded_tag(element.tag_name)
        || !has_only_whitespace(&element.children)
    {
        return;
    }

    checker.report_diagnostic(
        &EmptyTagPair {
            tag: element.tag_name.into(),
        },
        checker.source_span(element.tag_name),
    );
}
