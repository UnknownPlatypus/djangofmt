use std::borrow::Cow;

use markup_fmt::ast::NativeAttribute;
use rustywind_core::{RustyWind, SourceLanguage};

use crate::Checker;
use crate::fix::{Edit, Fix, FixAvailability};
use crate::registry::{Rule, RuleCategory};
use crate::violation::{Violation, ViolationMetadata, derive_message_formats};

/// ## What it does
/// Checks for `class` attributes whose Tailwind CSS utility classes are not in the canonical order
/// produced by the Tailwind class sorter.
///
/// ## Why is this bad?
/// Tailwind recommends a single, deterministic class order so the same set of utilities always
/// appears the same way in the source. Sorting them automatically removes the effort of arranging
/// classes by hand and keeps diffs focused on real changes instead of reordering churn.
///
/// The fix also removes duplicate classes.
///
/// ## Example
/// ```html
/// <button class="sm:py-3 text-white px-4 py-2 bg-sky-700 hover:bg-sky-800 sm:px-8">...</button>
/// ```
///
/// Use instead:
/// ```html
/// <button class="bg-sky-700 px-4 py-2 text-white hover:bg-sky-800 sm:px-8 sm:py-3">...</button>
/// ```
///
/// ## Options
/// - `lint.unsorted-tailwind-classes.prefix`
///
/// ## References
/// - [Tailwind CSS: Automatic class sorting](https://tailwindcss.com/blog/automatic-class-sorting-with-prettier)
#[derive(Debug, PartialEq, Eq, ViolationMetadata)]
#[violation_metadata(stable_since = "1.0.0")]
pub struct UnsortedTailwindClasses;

impl Violation for UnsortedTailwindClasses {
    const RULE: Rule = Rule::UnsortedTailwindClasses;
    const CATEGORY: RuleCategory = RuleCategory::Pedantic;
    const FIX_AVAILABILITY: FixAvailability = FixAvailability::Always;

    #[derive_message_formats]
    fn message(&self) -> Cow<'static, str> {
        "Unsorted Tailwind CSS classes".into()
    }

    fn fix_title(&self) -> Option<&'static str> {
        Some("Sort Tailwind CSS classes")
    }
}

// The caller gates this on the `class` attribute name.
pub fn check(checker: &Checker<'_>, attr: &NativeAttribute<'_>) {
    let NativeAttribute {
        value: Some((value_str, _)),
        ..
    } = attr
    else {
        return;
    };

    if is_trivially_sorted(value_str) {
        return;
    }

    let sorted = RustyWind {
        tailwind_prefix: checker
            .context()
            .settings()
            .unsorted_tailwind_classes
            .prefix
            .clone(),
        // Keep the original whitespace so multi-line class attributes retain their shape.
        preserve_whitespace: true,
        ..RustyWind::default()
    }
    .sort_class_value(value_str, SourceLanguage::Django);
    if sorted == *value_str {
        return;
    }

    let span = checker.source_span(value_str);
    let mut guard = checker.report_diagnostic(&UnsortedTailwindClasses, span);
    guard.set_fix(Fix::safe_edit(Edit::replacement(sorted.into_owned(), span)));
}

/// Returns `true` when `value` is empty/whitespace or a single ASCII token, which cannot be
/// reordered or deduplicated. Any non-ASCII byte falls through to `rustywind_core`.
fn is_trivially_sorted(value: &str) -> bool {
    value.trim_ascii().is_empty()
        || !value
            .bytes()
            .any(|b| b.is_ascii_whitespace() || !b.is_ascii())
}

#[cfg(test)]
mod tests {
    use markup_fmt::Language;
    use rustywind_core::{RustyWind, SourceLanguage};

    use super::is_trivially_sorted;
    use crate::{Rule, RuleSet, Settings, lint_source};

    #[test]
    fn single_ascii_token_is_unchanged_by_rustywind() {
        assert!(is_trivially_sorted(""));
        assert!(is_trivially_sorted("   "));

        let sorter = RustyWind {
            preserve_whitespace: true,
            ..RustyWind::default()
        };
        for value in [
            "btn",
            "hover:bg-sky-800",
            "{{cls}}",
            "{%if%}a{%endif%}",
            "a-b_c:1/2",
            "[mask-image:url(foo)]",
        ] {
            assert!(
                is_trivially_sorted(value),
                "{value:?} should hit the fast path"
            );
            assert_eq!(
                sorter.sort_class_value(value, SourceLanguage::Django),
                value,
                "{value:?}"
            );
        }

        for value in ["p-4 flex", "  btn  ", "café", "é"] {
            assert!(
                !is_trivially_sorted(value),
                "{value:?} should fall through to rustywind_core"
            );
        }
    }

    #[test]
    fn multi_class_values_are_still_flagged() {
        let settings = Settings {
            rules: RuleSet::from_rule(Rule::UnsortedTailwindClasses),
            ..Settings::default()
        };
        let lint = |source| lint_source(source, Language::Django, &[], &settings, None).unwrap();

        for clean in [
            r#"<div class="btn"></div>"#,
            r#"<div class="  btn  "></div>"#,
            r#"<div class="   "></div>"#,
            r#"<div class="café"></div>"#,
        ] {
            assert!(lint(clean).is_empty(), "{clean:?}");
        }

        for unsorted in [
            r#"<div class="p-4 flex"></div>"#,
            r#"<div class="  p-4 flex  "></div>"#,
            r#"<div class="p-4 p-4"></div>"#,
            r#"<div class="p-4 flex café"></div>"#,
        ] {
            let diagnostics = lint(unsorted);
            assert_eq!(diagnostics.len(), 1, "{unsorted:?}");
            assert_eq!(diagnostics[0].code, "unsorted-tailwind-classes");
        }
    }
}
