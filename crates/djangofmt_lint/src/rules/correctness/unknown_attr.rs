use std::borrow::Cow;

use markup_fmt::ast::{Element, NativeAttribute};

use crate::Checker;
use crate::html_spec::{ARIA_PREFIX, aria_names, takes_aria};
use crate::registry::{Rule, RuleCategory};
use crate::rules::helpers::{closest_match, contains_interpolation};
use crate::violation::{Violation, ViolationMetadata, derive_message_formats};

/// ## What it does
/// Checks for `aria-*` attributes the ARIA specification does not define.
///
/// ## Why is this bad?
/// Browsers and assistive technologies ignore an `aria-*` attribute they do not know, so a
/// misspelled one leaves the element without the name, description or state it was meant to have.
/// Nothing reports the mistake, and the page looks the same.
///
/// ## Example
///
/// ```html
/// <input type="password" aria-described-by="password-help">
/// ```
///
/// Use instead:
///
/// ```html
/// <input type="password" aria-describedby="password-help">
/// ```
///
/// ## References
/// - [WAI-ARIA: Definitions of States and Properties](https://www.w3.org/TR/wai-aria/#state_prop_def)
#[derive(Debug, PartialEq, Eq, ViolationMetadata)]
#[violation_metadata(stable_since = "NEXT_DJANGOFMT_VERSION")]
pub struct UnknownAttr<'a> {
    pub attribute: &'a str,
    /// The closest name, without its `aria-` prefix.
    pub suggestion: Option<&'static str>,
}

impl Violation for UnknownAttr<'_> {
    const RULE: Rule = Rule::UnknownAttr;
    const CATEGORY: RuleCategory = RuleCategory::Correctness;

    #[derive_message_formats]
    fn message(&self) -> Cow<'static, str> {
        format!("Unknown attribute `{}`", self.attribute).into()
    }

    fn help(&self) -> Option<Cow<'static, str>> {
        self.suggestion
            .map(|suffix| format!("Did you mean `{ARIA_PREFIX}{suffix}`?").into())
    }
}

/// The caller guarantees an `aria-*` attribute missing from the ARIA table.
pub fn check(checker: &Checker<'_>, attr: &NativeAttribute<'_>, element: &Element<'_>) {
    // A tag may render the end of the name, as in `aria-{% if named %}label="Menu"{% endif %}`.
    let rest = &checker.context().source()[checker.source_end(attr.name)..];
    if contains_interpolation(attr.name) || rest.starts_with("{%") || !takes_aria(element.tag_name)
    {
        return;
    }
    // Compared without the prefix they share, which would bring unrelated names close.
    let suffix = attr.name[ARIA_PREFIX.len()..].to_ascii_lowercase();
    let suffixes = aria_names()
        .filter_map(|name| name.strip_prefix(ARIA_PREFIX))
        // Two letters after a known name are no typo: `aria-labelby` means `aria-labelledby`.
        .filter(|known| {
            suffix
                .strip_prefix(known)
                .is_none_or(|extra| extra.len() < 2)
        });
    checker.report_diagnostic(
        &UnknownAttr {
            attribute: attr.name,
            suggestion: closest_match(&suffix, suffixes),
        },
        checker.source_span(attr.name),
    );
}
