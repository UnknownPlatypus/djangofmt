use std::borrow::Cow;

use markup_fmt::ast::{Element, NativeAttribute};

use crate::Checker;
use crate::html_spec::{self, AriaAttr, is_keyword, takes_aria};
use crate::registry::{Rule, RuleCategory};
use crate::rules::helpers::{closest_match, contains_interpolation};
use crate::violation::{Violation, ViolationMetadata, derive_message_formats};

/// The most keywords the help lists, so it stays under a dozen words.
const MAX_LISTED_KEYWORDS: usize = 8;

/// ## What it does
/// Checks for attributes whose value is not one of the keywords the HTML and ARIA specifications
/// allow, such as `<form method>`, `<img loading>`, `role` or `aria-live`.
///
/// ## Why is this bad?
/// Browsers silently ignore an unknown keyword and fall back to a default, which usually does not
/// match the author's intent: `<form method="put">` sends a `GET` request and
/// `<img loading="lazzy">` loads eagerly. An unknown `role` is dropped, so assistive technologies
/// announce the element as if it had none. These bugs are easy to miss because the page still renders.
///
/// ## Example
///
/// ```html
/// <form method="put"></form>
/// <div role="dialogue"></div>
/// ```
///
/// Use instead:
///
/// ```html
/// <form method="post"></form>
/// <div role="dialog"></div>
/// ```
///
/// ## References
/// - [HTML Living Standard: Keywords and enumerated attributes](https://html.spec.whatwg.org/multipage/common-microsyntaxes.html#keywords-and-enumerated-attributes)
/// - [WAI-ARIA: Definition of Roles](https://www.w3.org/TR/wai-aria/#role_definitions)
/// - [WAI-ARIA: Definitions of States and Properties](https://www.w3.org/TR/wai-aria/#state_prop_def)
#[derive(Debug, PartialEq, Eq, ViolationMetadata)]
#[violation_metadata(stable_since = "0.2.5")]
pub struct InvalidAttrValue<'a> {
    pub value: &'a str,
    pub attribute: &'a str,
    pub allowed: &'static [&'static str],
    pub suggestion: Option<&'static str>,
}

impl Violation for InvalidAttrValue<'_> {
    const RULE: Rule = Rule::InvalidAttrValue;
    const CATEGORY: RuleCategory = RuleCategory::Correctness;

    #[derive_message_formats]
    fn message(&self) -> Cow<'static, str> {
        format!(
            "Invalid value `{}` for attribute `{}`",
            self.value, self.attribute,
        )
        .into()
    }

    fn help(&self) -> Option<Cow<'static, str>> {
        if let Some(keyword) = self.suggestion {
            return Some(format!("Did you mean `{keyword}`?").into());
        }
        if self.allowed.len() > MAX_LISTED_KEYWORDS {
            return None;
        }
        let allowed: Vec<_> = self
            .allowed
            .iter()
            .map(|&keyword| if keyword.is_empty() { "\"\"" } else { keyword })
            .collect();
        Some(format!("Use one of: {}", allowed.join(", ")).into())
    }
}

/// Check a single attribute for a value outside its keywords.
pub fn check(checker: &Checker<'_>, attr: &NativeAttribute<'_>, element: &Element<'_>) {
    let NativeAttribute {
        name,
        value: Some((value, _)),
        ..
    } = attr
    else {
        return;
    };
    if let Some(candidate) = html_spec::candidate(name) {
        check_candidate(checker, candidate, element.tag_name, name, value);
    }
}

/// Out of line so the common non-keyword attribute path needs no stack frame.
#[inline(never)]
fn check_candidate(
    checker: &Checker<'_>,
    candidate: &'static html_spec::Attr,
    tag: &str,
    name: &str,
    value: &str,
) {
    let Some(keywords) = candidate.keywords(tag, name) else {
        return;
    };
    if is_keyword(keywords, value) || is_dynamic(value) {
        return;
    }
    report_invalid(checker, name, value, keywords);
}

/// Check `role` or an `aria-*` attribute for words outside its keywords.
pub fn check_aria(
    checker: &Checker<'_>,
    attr: &NativeAttribute<'_>,
    element: &Element<'_>,
    aria: &'static AriaAttr,
) {
    let Some((value, _)) = attr.value else {
        return;
    };
    for keyword in aria.invalid_keywords(value) {
        if is_dynamic(value) || !takes_aria(element.tag_name) {
            return;
        }
        report_invalid(checker, attr.name, keyword, aria.keywords);
    }
}

/// Whether the browser may read another value than the source shows.
/// A character reference such as `la&#122;y` may decode to a keyword.
#[cold]
fn is_dynamic(value: &str) -> bool {
    contains_interpolation(value)
        || value
            .split_once('&')
            .is_some_and(|(_, rest)| rest.contains(';'))
}

#[cold]
fn report_invalid(
    checker: &Checker<'_>,
    name: &str,
    value: &str,
    keywords: &'static [&'static str],
) {
    checker.report_diagnostic(
        &InvalidAttrValue {
            value,
            attribute: name,
            allowed: keywords,
            suggestion: closest_match(&value.to_ascii_lowercase(), keywords.iter().copied()),
        },
        checker.source_span(value),
    );
}
