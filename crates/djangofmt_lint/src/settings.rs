use strum::IntoEnumIterator;

use crate::django_version::DjangoVersion;
use crate::registry::Rule;
use crate::rule_selector::{RuleSelector, SelectionWarning};
use crate::rule_set::RuleSet;

/// Per-rule config is keyed by rule name, since djangofmt has no plugin grouping to key it by.
pub mod endblock_label {
    /// Settings for [`crate::registry::Rule::EndblockLabel`].
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct Settings {
        /// The `custom-blocks` whose end tag takes a label matching their single argument.
        pub custom_blocks: Vec<String>,
    }
}

pub mod unsafe_js_interpolation {
    /// Settings for [`crate::registry::Rule::UnsafeJsInterpolation`].
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct Settings {
        /// Filters whose output is safe in JavaScript, besides the built-in ones.
        pub safe_filters: Vec<String>,
    }
}

pub mod unsorted_tailwind_classes {
    /// Settings for [`crate::registry::Rule::UnsortedTailwindClasses`].
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct Settings {
        /// Custom Tailwind prefix (e.g. `tw-` for v3, `tw:` for v4). `None` means no prefix.
        pub prefix: Option<String>,
    }
}

/// Configuration settings for the linter.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The set of rules that are active for this run.
    pub rules: RuleSet,
    /// The Django version the templates target. `None` keeps version-gated rules off.
    pub target_version: Option<DjangoVersion>,
    pub endblock_label: endblock_label::Settings,
    pub unsafe_js_interpolation: unsafe_js_interpolation::Settings,
    pub unsorted_tailwind_classes: unsorted_tailwind_classes::Settings,
}

impl Default for Settings {
    /// The default selection: every stable rule outside `pedantic`, preview rules disabled.
    fn default() -> Self {
        LintConfiguration::default().into_settings().0
    }
}

impl Settings {
    /// Every runnable rule, including preview rules.
    ///
    /// Targets [`DjangoVersion::MAX`] so that version-gated rules run too.
    #[must_use]
    pub fn all() -> Self {
        Self {
            rules: Rule::iter()
                .filter(|rule| !rule.is_deprecated() && !rule.is_removed())
                .collect(),
            target_version: Some(DjangoVersion::MAX),
            endblock_label: endblock_label::Settings::default(),
            unsafe_js_interpolation: unsafe_js_interpolation::Settings::default(),
            unsorted_tailwind_classes: unsorted_tailwind_classes::Settings::default(),
        }
    }

    /// Check if a specific rule is enabled.
    #[must_use]
    #[inline]
    pub const fn is_enabled(&self, rule: Rule) -> bool {
        self.rules.contains(rule)
    }
}

/// Raw lint input, merged from CLI flags and `[tool.djangofmt.lint]`, resolved into a [`Settings`]
/// by [`LintConfiguration::into_settings`].
#[derive(Debug, Clone, Default)]
pub struct LintConfiguration {
    /// Selectors to enable. `None` falls back to the default selection (`category:default`).
    pub select: Option<Vec<RuleSelector>>,
    /// Selectors to disable.
    pub ignore: Vec<RuleSelector>,
    /// Whether preview rules are enabled.
    pub preview: bool,
    /// The Django version the templates target.
    pub target_version: Option<DjangoVersion>,
    pub endblock_label: endblock_label::Settings,
    pub unsafe_js_interpolation: unsafe_js_interpolation::Settings,
    pub unsorted_tailwind_classes: unsorted_tailwind_classes::Settings,
}

impl LintConfiguration {
    /// Resolve the selection into a [`Settings`] plus any non-fatal warnings.
    ///
    /// Selectors are applied in ascending specificity (`all` < category < rule),
    /// so a more specific selector always wins over a broader one regardless of order.
    /// On an equal-specificity tie, `ignore` wins over `select`.
    #[must_use]
    pub fn into_settings(self) -> (Settings, Vec<SelectionWarning>) {
        let select = self.select.unwrap_or_else(|| vec![RuleSelector::Default]);
        let preview = self.preview;

        let mut items: Vec<(RuleSelector, bool)> = select
            .into_iter()
            .map(|selector| (selector, true))
            .chain(self.ignore.into_iter().map(|selector| (selector, false)))
            .collect();
        items.sort_by_key(|(selector, is_select)| {
            (selector.specificity(), u8::from(!*is_select), *selector)
        });
        items.dedup();

        let mut rules = RuleSet::default();
        let mut warnings = Vec::new();
        for (selector, is_select) in items {
            if is_select && selector.is_exact() {
                for rule in selector.all_rules() {
                    if rule.is_removed() {
                        warnings.push(SelectionWarning::RemovedRuleSelected(rule));
                    } else if rule.is_preview() && !preview {
                        warnings.push(SelectionWarning::PreviewRuleSkipped(rule));
                    } else if rule.is_deprecated() {
                        warnings.push(SelectionWarning::DeprecatedRuleSelected(rule));
                    }
                }
            }

            for rule in selector.rules(preview) {
                if is_select {
                    rules.insert(rule);
                } else {
                    rules.remove(rule);
                }
            }
        }

        (
            Settings {
                rules,
                target_version: self.target_version,
                endblock_label: self.endblock_label,
                unsafe_js_interpolation: self.unsafe_js_interpolation,
                unsorted_tailwind_classes: self.unsorted_tailwind_classes,
            },
            warnings,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;
    use strum::VariantNames;

    use super::{LintConfiguration, Settings};
    use crate::registry::{Rule, RuleCategory};
    use crate::rule_selector::{ALL_GROUP, DEFAULT_GROUP, RuleSelector, SelectionWarning};
    use djangofmt_syntax::ReservedCode;

    /// a bare rule in `select` (specificity 2) beats a `category:` in `ignore` (specificity 1), which beats `category:all` (specificity 0).
    #[test]
    fn specificity_resolution_is_order_independent() {
        let selection = LintConfiguration {
            select: Some(vec![RuleSelector::All, RuleSelector::Rule(Rule::UseHttps)]),
            ignore: vec![RuleSelector::Category(RuleCategory::Suspicious)],
            preview: false,
            ..LintConfiguration::default()
        };
        let (settings, warnings) = selection.into_settings();
        assert_eq!(warnings, Vec::<SelectionWarning>::new());

        // The whole suspicious category is off...
        assert!(!settings.is_enabled(Rule::JavascriptUrl));
        assert!(!settings.is_enabled(Rule::DuplicateAttr));
        // ...except use-https, re-enabled by the more specific bare selector.
        assert!(settings.is_enabled(Rule::UseHttps));
        // Other stable categories remain on.
        assert!(settings.is_enabled(Rule::InvalidAttrValue));
    }

    #[test]
    fn ignore_wins_a_specificity_tie() {
        let (settings, _) = LintConfiguration {
            select: Some(vec![RuleSelector::Rule(Rule::UseHttps)]),
            ignore: vec![RuleSelector::Rule(Rule::UseHttps)],
            ..LintConfiguration::default()
        }
        .into_settings();
        assert!(!settings.is_enabled(Rule::UseHttps));
    }

    #[test]
    fn default_excludes_preview_and_pedantic_but_all_includes_them() {
        let default = Settings::default();
        assert!(!default.is_enabled(Rule::DjangoUrlPattern)); // preview rule
        assert!(!default.is_enabled(Rule::TableHeaderMissingScope)); // pedantic rule
        assert!(default.is_enabled(Rule::InvalidAttrValue));

        let all = Settings::all();
        assert!(all.is_enabled(Rule::DjangoUrlPattern));
        assert!(all.is_enabled(Rule::TableHeaderMissingScope));
        assert!(all.is_enabled(Rule::InvalidAttrValue));

        // `category:all` is the only way back to every stable rule.
        let select_all = LintConfiguration {
            select: Some(vec![RuleSelector::All]),
            ..LintConfiguration::default()
        }
        .into_settings()
        .0;
        assert!(select_all.is_enabled(Rule::TableHeaderMissingScope));
        assert!(!select_all.is_enabled(Rule::DjangoUrlPattern));
    }

    #[test]
    fn preview_gate_for_category_and_explicit_rule() {
        // category:all with preview on includes preview rules.
        let all_rules = LintConfiguration {
            preview: true,
            ..LintConfiguration::default()
        }
        .into_settings()
        .0;
        assert!(all_rules.is_enabled(Rule::DjangoUrlPattern));

        // Naming a preview rule without preview warns and skips it.
        let (settings, warnings) = LintConfiguration {
            select: Some(vec![RuleSelector::Rule(Rule::DjangoUrlPattern)]),
            ..LintConfiguration::default()
        }
        .into_settings();
        assert!(!settings.is_enabled(Rule::DjangoUrlPattern));
        assert_eq!(
            warnings,
            vec![SelectionWarning::PreviewRuleSkipped(Rule::DjangoUrlPattern)]
        );
    }

    /// A selector listed twice is collapsed even when another selector sits between the duplicates.
    #[test]
    fn duplicate_selectors_are_deduped() {
        let (settings, warnings) = LintConfiguration {
            select: Some(vec![
                RuleSelector::Rule(Rule::DjangoUrlPattern),
                RuleSelector::Rule(Rule::UseHttps),
                RuleSelector::Rule(Rule::DjangoUrlPattern),
            ]),
            ..LintConfiguration::default()
        }
        .into_settings();

        assert!(settings.is_enabled(Rule::UseHttps));
        assert!(!settings.is_enabled(Rule::DjangoUrlPattern));
        assert_eq!(
            warnings,
            vec![SelectionWarning::PreviewRuleSkipped(Rule::DjangoUrlPattern)]
        );
    }

    #[test]
    fn no_rule_name_collides_with_a_reserved_word() {
        for word in [ALL_GROUP, DEFAULT_GROUP]
            .into_iter()
            .chain(ReservedCode::VARIANTS.iter().copied())
            .chain(RuleCategory::VARIANTS.iter().copied())
        {
            assert!(
                Rule::from_str(word).is_err(),
                "reserved word `{word}` collides with a rule name"
            );
        }
    }
}
