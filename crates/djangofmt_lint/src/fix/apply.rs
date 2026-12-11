//! Fix applier and re-lint loop.
//!
//! [`apply_fixes`] runs a single forward pass over the source, applying
//! non-overlapping, non-isolation-conflicted fixes from the supplied
//! diagnostic list. [`lint_fix`] drives the multi-pass cascade (parse,
//! lint, apply, re-parse) up to [`MAX_FIX_ITERATIONS`].

use std::borrow::Cow;
use std::path::Path;

use markup_fmt::SyntaxError;
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;

use crate::fix::{Applicability, Edit, IsolationLevel};
use crate::{LintDiagnostic, LintInput, Settings};

/// Metadata about a single applied fix, captured for `--show-fixes`.
#[derive(Debug, Clone)]
pub struct AppliedFix {
    /// Rule code of the diagnostic the fix came from.
    pub code: &'static str,
    /// Short imperative summary of the fix, if the rule provided one.
    pub fix_title: Option<&'static str>,
}

/// Result of a single fix-application pass.
#[derive(Debug)]
pub struct ApplyResult {
    /// The fixed source.
    pub output: String,
    /// Number of fixes applied.
    pub applied_count: usize,
    /// Metadata for each applied fix, in application order.
    ///
    /// Used by the CLI's `--show-fixes` to render per-rule counts.
    pub applied_fixes: Vec<AppliedFix>,
}

/// Maximum number of fix iterations before giving up.
pub const MAX_FIX_ITERATIONS: usize = 10;

/// Apply all fixes from `diagnostics` whose applicability is at least
/// `threshold` to `source`.
///
/// Strict `<` is used for overlap detection, so two adjacent insertions at the same byte offset
/// can both apply.
#[must_use]
pub fn apply_fixes(
    source: &str,
    diagnostics: &[LintDiagnostic],
    threshold: Applicability,
) -> ApplyResult {
    let mut fixable: Vec<&LintDiagnostic> = diagnostics
        .iter()
        .filter(|d| d.fix.as_ref().is_some_and(|f| f.applies(threshold)))
        .collect();

    fixable.sort_by_key(|d| {
        d.fix
            .as_ref()
            .and_then(crate::fix::Fix::min_start)
            .unwrap_or(usize::MAX)
    });

    let mut output = String::with_capacity(source.len());
    let mut last_pos: usize = 0;
    let mut applied_count = 0usize;
    let mut applied_groups: FxHashSet<u32> = FxHashSet::default();
    let mut applied_fixes: Vec<AppliedFix> = Vec::new();
    let mut applied_edits: Vec<&Edit> = Vec::new();

    for diag in fixable {
        let Some(fix) = diag.fix.as_ref() else {
            continue;
        };
        // An edit several fixes share, such as a `{% load %}` they all need, applies once.
        let edits: SmallVec<[&Edit; 2]> = fix
            .edits()
            .iter()
            .filter(|edit| !applied_edits.contains(edit))
            .collect();
        let Some(first) = edits.first() else {
            continue;
        };

        if let IsolationLevel::Group(id) = fix.isolation()
            && applied_groups.contains(&id)
        {
            continue;
        }

        // Strict `<` so adjacent insertions at the same offset can both apply.
        if first.start() < last_pos {
            continue;
        }

        for edit in &edits {
            output.push_str(&source[last_pos..edit.start()]);
            if let Some(content) = edit.content() {
                output.push_str(content);
            }
            last_pos = edit.end();
        }
        applied_edits.extend(edits);

        if let IsolationLevel::Group(id) = fix.isolation() {
            applied_groups.insert(id);
        }
        applied_count += 1;
        applied_fixes.push(AppliedFix {
            code: diag.code,
            fix_title: diag.fix_title,
        });
    }

    output.push_str(&source[last_pos..]);

    ApplyResult {
        output,
        applied_count,
        applied_fixes,
    }
}

/// Per-rule summary for `--show-fixes` output.
#[derive(Debug, Clone, Default)]
pub struct RuleFixSummary {
    /// Number of fixes applied for this rule across all iterations.
    pub count: usize,
    /// Short imperative summary of the fix, if the rule provided one.
    pub fix_title: Option<&'static str>,
}

/// Result of [`lint_fix`].
#[derive(Debug)]
pub struct FixerResult {
    /// The (possibly fixed) source.
    pub source: String,
    /// Diagnostics remaining after the final iteration.
    pub remaining_diagnostics: Vec<LintDiagnostic>,
    /// Total fixes applied across iterations.
    pub applied_count: usize,
    /// Per-rule applied summaries, used by `--show-fixes`.
    pub applied_by_rule: FxHashMap<&'static str, RuleFixSummary>,
    /// Whether `source` only got its leading comment linted, see `parse_or_quarantine`.
    pub quarantined: bool,
}

/// Errors from [`lint_fix`].
#[derive(Debug, thiserror::Error)]
pub enum FixerError {
    /// `source` failed to parse; no fix was attempted.
    #[error("source failed to parse, no fix was attempted")]
    InitialParse(#[source] SyntaxError),
    /// A fix introduced a syntax error in source that previously parsed.
    #[error("a fix introduced a syntax error at iteration {iteration}")]
    SyntaxRegression {
        iteration: usize,
        #[source]
        error: SyntaxError,
    },
}

/// Run the lint-and-fix loop on `source`.
///
/// 1. Parse → lint → apply.
/// 2. If anything was applied, re-parse and repeat up to [`MAX_FIX_ITERATIONS`].
/// 3. Bail with [`FixerError::InitialParse`] if `source` never parsed,
///    or [`FixerError::SyntaxRegression`] if a fix broke source that previously parsed.
/// 4. On convergence-failure (iteration limit reached with more fixes pending),
///    log a warning and return the work done so far.
///
/// `path` is forwarded to path-aware rules; pass [`None`] when there is no backing file.
pub fn lint_fix(
    source: &str,
    settings: &Settings,
    profile: markup_fmt::Language,
    custom_blocks: &[String],
    threshold: Applicability,
    path: Option<&Path>,
) -> Result<FixerResult, FixerError> {
    fix_loop(source, profile, custom_blocks, threshold, |input| {
        input.check(settings, path)
    })
}

/// [`lint_fix`] with the lint step passed in, so tests can feed it fixes no rule makes.
fn fix_loop(
    source: &str,
    profile: markup_fmt::Language,
    custom_blocks: &[String],
    threshold: Applicability,
    check: impl Fn(&LintInput<'_>) -> Vec<LintDiagnostic>,
) -> Result<FixerResult, FixerError> {
    let mut current: Cow<'_, str> = Cow::Borrowed(source);
    let mut total_applied = 0usize;
    let mut iterations = 0usize;
    let mut quarantined = false;
    let mut applied_by_rule: FxHashMap<&'static str, RuleFixSummary> = FxHashMap::default();

    loop {
        if iterations >= MAX_FIX_ITERATIONS {
            tracing::warn!(
                "Fix iteration limit reached; remaining diagnostics may be fixable on a second run."
            );
            return Ok(FixerResult {
                source: current.into_owned(),
                // Diagnostics from the previous iteration are span-aligned to
                // the pre-apply source, not to `current`; rather than return
                // mismatched spans, drop them. A re-run will re-derive them.
                remaining_diagnostics: Vec::new(),
                applied_count: total_applied,
                applied_by_rule,
                quarantined,
            });
        }

        let input = match crate::parse_or_quarantine(&current, profile, custom_blocks) {
            Ok(input) => input,
            Err(err) if iterations > 0 => {
                return Err(FixerError::SyntaxRegression {
                    iteration: iterations,
                    error: err,
                });
            }
            Err(err) => return Err(FixerError::InitialParse(err)),
        };
        if iterations == 0 {
            quarantined = input.quarantined();
        } else if !quarantined && let Some(error) = input.syntax_error {
            // A file that parsed on the first pass and no longer does was broken by a fix.
            return Err(FixerError::SyntaxRegression {
                iteration: iterations,
                error,
            });
        }

        let diagnostics = check(&input);
        let result = apply_fixes(&current, &diagnostics, threshold);
        for applied in &result.applied_fixes {
            let entry = applied_by_rule.entry(applied.code).or_default();
            entry.count += 1;
            if entry.fix_title.is_none() {
                entry.fix_title = applied.fix_title;
            }
        }

        if result.applied_count == 0 {
            return Ok(FixerResult {
                source: current.into_owned(),
                remaining_diagnostics: diagnostics,
                applied_count: total_applied,
                applied_by_rule,
                quarantined,
            });
        }

        total_applied += result.applied_count;
        current = Cow::Owned(result.output);
        iterations += 1;
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::fix::Fix;

    use djangofmt_syntax::span;

    fn diag_with_fix(fix: Fix) -> LintDiagnostic {
        LintDiagnostic {
            code: "test-rule",
            message: "test".into(),
            span: span(0, 0),
            help: None,
            fix: Some(fix),
            fix_title: None,
        }
    }

    fn diag_without_fix() -> LintDiagnostic {
        LintDiagnostic {
            code: "test-rule",
            message: "test".into(),
            span: span(0, 0),
            help: None,
            fix: None,
            fix_title: None,
        }
    }

    #[test]
    fn multiple_non_overlapping() {
        let source = "abcdefghij";
        let diags = vec![
            diag_with_fix(Fix::safe_edit(Edit::replacement("X", span(0, 1)))),
            diag_with_fix(Fix::safe_edit(Edit::replacement("Y", span(5, 1)))),
        ];
        let result = apply_fixes(source, &diags, Applicability::Safe);
        assert_eq!(result.output, "XbcdeYghij");
        assert_eq!(result.applied_count, 2);
    }

    #[test]
    fn overlap_rejected() {
        let source = "abcdefghij";
        let diags = vec![
            diag_with_fix(Fix::safe_edit(Edit::replacement("XX", span(0, 5)))),
            diag_with_fix(Fix::safe_edit(Edit::replacement("YY", span(2, 5)))),
        ];
        let result = apply_fixes(source, &diags, Applicability::Safe);
        // First one applied, second overlaps and is skipped.
        assert_eq!(result.output, "XXfghij");
        assert_eq!(result.applied_count, 1);
    }

    #[test]
    fn isolation_groups() {
        let source = "abcdefghij";
        let diags = vec![
            diag_with_fix(
                Fix::safe_edit(Edit::replacement("X", span(0, 1)))
                    .isolate(IsolationLevel::Group(1)),
            ),
            diag_with_fix(
                Fix::safe_edit(Edit::replacement("Y", span(5, 1)))
                    .isolate(IsolationLevel::Group(1)),
            ),
        ];
        let result = apply_fixes(source, &diags, Applicability::Safe);
        // Only the first fix in group 1 applies.
        assert_eq!(result.output, "Xbcdefghij");
        assert_eq!(result.applied_count, 1);
    }

    #[test]
    fn applicability_filtering() {
        let source = "abcdefghij";
        let diags = vec![
            diag_with_fix(Fix::safe_edit(Edit::replacement("S", span(0, 1)))),
            diag_with_fix(Fix::unsafe_edit(Edit::replacement("U", span(2, 1)))),
        ];

        // Safe threshold: only the safe fix applies.
        let result = apply_fixes(source, &diags, Applicability::Safe);
        assert_eq!(result.output, "Sbcdefghij");
        assert_eq!(result.applied_count, 1);

        // Unsafe threshold: safe + unsafe apply.
        let result = apply_fixes(source, &diags, Applicability::Unsafe);
        assert_eq!(result.output, "SbUdefghij");
        assert_eq!(result.applied_count, 2);
    }

    #[test]
    fn deletion() {
        let source = "abcdefghij";
        let diags = vec![diag_with_fix(Fix::safe_edit(Edit::deletion(span(2, 3))))];
        let result = apply_fixes(source, &diags, Applicability::Safe);
        assert_eq!(result.output, "abfghij");
        assert_eq!(result.applied_count, 1);
    }

    #[test]
    fn insertion_at_same_offset() {
        // Two adjacent insertions at the same byte offset can both apply
        // (strict `<` overlap semantics).
        let source = "abc";
        let diags = vec![
            diag_with_fix(Fix::safe_edit(Edit::insertion("X", 1))),
            diag_with_fix(Fix::safe_edit(Edit::insertion("Y", 1))),
        ];
        let result = apply_fixes(source, &diags, Applicability::Safe);
        assert_eq!(result.output, "aXYbc");
        assert_eq!(result.applied_count, 2);
    }

    #[test]
    fn ignores_diagnostics_without_fix() {
        let source = "abc";
        let diags = vec![
            diag_without_fix(),
            diag_with_fix(Fix::safe_edit(Edit::replacement("X", span(0, 1)))),
        ];
        let result = apply_fixes(source, &diags, Applicability::Safe);
        assert_eq!(result.output, "Xbc");
        assert_eq!(result.applied_count, 1);
    }

    #[test]
    fn empty_diagnostics() {
        let source = "abc";
        let result = apply_fixes(source, &[], Applicability::Safe);
        assert_eq!(result.output, "abc");
        assert_eq!(result.applied_count, 0);
    }

    #[test]
    fn lint_fix_no_op_leaves_source_unchanged() {
        let source = "<div></div>";
        let settings = Settings::all();
        let result = lint_fix(
            source,
            &settings,
            markup_fmt::Language::Django,
            &[],
            Applicability::Safe,
            None,
        )
        .expect("lint_fix");
        assert_eq!(result.source, source);
        assert_eq!(result.applied_count, 0);
    }

    #[test]
    fn lint_fix_stops_at_the_iteration_limit() {
        let result = fix_loop(
            "<p></p>",
            markup_fmt::Language::Django,
            &[],
            Applicability::Safe,
            |_| vec![diag_with_fix(Fix::safe_edit(Edit::insertion(" ", 0)))],
        )
        .expect("fix_loop");
        assert_eq!(result.applied_count, MAX_FIX_ITERATIONS);
        assert_eq!(result.source.len(), "<p></p>".len() + MAX_FIX_ITERATIONS);
        assert!(result.remaining_diagnostics.is_empty());
    }

    #[test]
    fn lint_fix_reports_a_fix_that_breaks_the_syntax() {
        // The second source leads with a comment that would quarantine the broken output.
        for source in [
            "<p></p>",
            "{# djangofmt: file-ignore[invalid-syntax] #}\n<p></p>",
        ] {
            // `<p id=></p>` does not parse.
            let fix = Fix::safe_edit(Edit::insertion(" id=", source.len() - "></p>".len()));
            let result = fix_loop(
                source,
                markup_fmt::Language::Django,
                &[],
                Applicability::Safe,
                |_| vec![diag_with_fix(fix.clone())],
            );
            assert!(
                matches!(
                    result,
                    Err(FixerError::SyntaxRegression { iteration: 1, .. })
                ),
                "{source}"
            );
        }
    }
}
