//! [`LintContext`] and [`DiagnosticGuard`].
//!
//! The `LintContext` owns the diagnostic buffer and is shared by reference with every pass.
//! Reporting a diagnostic returns a guard that buffers a partial diagnostic; on Drop the guard
//! pushes it into the context's buffer.

use std::cell::{Ref, RefCell};
use std::ops::Range;
use std::path::Path;

use markup_fmt::Language;
use miette::SourceSpan;

use crate::LintDiagnostic;
use crate::Settings;
use crate::fix::Fix;
use crate::registry::Rule;
use crate::violation::Violation;
use djangofmt_syntax::span;

/// A type for collecting diagnostics in a given file.
///
/// [`LintContext::report_diagnostic`] can be used to obtain a [`DiagnosticGuard`], which will push
/// a [`Violation`] to the contained [`LintDiagnostic`] collection on `Drop`.
#[derive(Debug)]
pub struct LintContext<'a> {
    diagnostics: RefCell<Vec<LintDiagnostic>>,
    source: &'a str,
    settings: &'a Settings,
    language: Language,
    path: Option<&'a Path>,
    quarantined: bool,
    /// Byte ranges of the Jinja `{% raw %}` bodies the AST pass has walked.
    raw_bodies: RefCell<Vec<Range<usize>>>,
}

impl<'a> LintContext<'a> {
    #[must_use]
    pub const fn new(
        source: &'a str,
        settings: &'a Settings,
        language: Language,
        path: Option<&'a Path>,
        quarantined: bool,
    ) -> Self {
        Self {
            source,
            settings,
            language,
            path,
            quarantined,
            diagnostics: RefCell::new(Vec::new()),
            raw_bodies: RefCell::new(Vec::new()),
        }
    }

    /// The source code being linted.
    #[must_use]
    pub const fn source(&self) -> &'a str {
        self.source
    }

    /// The template language the source is parsed as.
    #[must_use]
    pub const fn language(&self) -> Language {
        self.language
    }

    /// The path of the file being linted, or [`None`] when there is no backing file.
    #[must_use]
    pub const fn path(&self) -> Option<&'a Path> {
        self.path
    }

    /// Whether this run lints only the leading comment of a quarantined file.
    #[must_use]
    pub const fn is_quarantined(&self) -> bool {
        self.quarantined
    }

    /// The settings active for this run.
    #[must_use]
    pub const fn settings(&self) -> &'a Settings {
        self.settings
    }

    /// Returns whether the given rule should be checked.
    #[must_use]
    #[inline]
    pub const fn is_rule_enabled(&self, rule: Rule) -> bool {
        self.settings.rules.contains(rule)
    }

    /// Compute the byte offset of `slice` within the source.
    ///
    /// # Panics
    ///
    /// Panics if `slice` is not a subslice of the source.
    #[must_use]
    pub fn source_offset(&self, slice: &str) -> usize {
        let src_start = self.source.as_ptr() as usize;
        let src_end = src_start + self.source.len();
        let slice_start = slice.as_ptr() as usize;
        let slice_end = slice_start + slice.len();

        assert!(
            slice_start >= src_start && slice_end <= src_end,
            "slice must be a subslice of self.source"
        );

        slice_start - src_start
    }

    /// The byte offset just past `slice` within the source.
    ///
    /// # Panics
    ///
    /// Panics if `slice` is not a subslice of the source.
    #[must_use]
    pub fn source_end(&self, slice: &str) -> usize {
        self.source_offset(slice) + slice.len()
    }

    /// The span of `slice` within the source.
    ///
    /// # Panics
    ///
    /// Panics if `slice` is not a subslice of the source.
    #[must_use]
    pub fn source_span(&self, slice: &str) -> SourceSpan {
        span(self.source_offset(slice), slice.len())
    }

    /// Record the byte range of a Jinja `{% raw %}` body.
    pub fn record_raw_body(&self, body: Range<usize>) {
        self.raw_bodies.borrow_mut().push(body);
    }

    /// Whether `offset` lies in a Jinja `{% raw %}` body, where a comment is literal text.
    #[must_use]
    pub fn in_raw_body(&self, offset: usize) -> bool {
        self.raw_bodies
            .borrow()
            .iter()
            .any(|body| body.contains(&offset))
    }

    /// Build a guard for a rule the caller has already gated with
    /// [`Self::is_rule_enabled`].
    pub fn report_diagnostic<V: Violation>(
        &self,
        violation: &V,
        span: SourceSpan,
    ) -> DiagnosticGuard<'_, 'a> {
        DiagnosticGuard {
            context: self,
            diagnostic: Some(LintDiagnostic {
                code: V::RULE.into(),
                message: violation.message(),
                span,
                help: violation.help(),
                fix: None,
                fix_title: violation.fix_title(),
            }),
        }
    }

    /// The diagnostics collected so far.
    pub fn diagnostics(&self) -> Ref<'_, [LintDiagnostic]> {
        Ref::map(self.diagnostics.borrow(), Vec::as_slice)
    }

    /// Drop every diagnostic `keep` rejects: suppression applies once all rules have run.
    pub fn retain_diagnostics(&self, keep: impl FnMut(&LintDiagnostic) -> bool) {
        self.diagnostics.borrow_mut().retain(keep);
    }

    /// Consume the context and return the collected diagnostics.
    #[must_use]
    pub fn into_diagnostics(self) -> Vec<LintDiagnostic> {
        self.diagnostics.into_inner()
    }
}

/// Guard that holds a partially-built diagnostic and pushes it on Drop.
#[derive(Debug)]
pub struct DiagnosticGuard<'ctx, 'a> {
    context: &'ctx LintContext<'a>,
    diagnostic: Option<LintDiagnostic>,
}

impl DiagnosticGuard<'_, '_> {
    /// Attach a fix. Stored on the diagnostic; applicability gating happens
    /// at apply time.
    pub fn set_fix(&mut self, fix: Fix) {
        if let Some(diag) = self.diagnostic.as_mut() {
            diag.fix = Some(fix);
        }
    }
}

impl Drop for DiagnosticGuard<'_, '_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // Don't push half-built diagnostics if we're unwinding.
            return;
        }
        if let Some(diag) = self.diagnostic.take() {
            self.context.diagnostics.borrow_mut().push(diag);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "subslice")]
    fn source_offset_rejects_a_slice_running_past_the_source() {
        let text = "<p>a</p><p>b</p>";
        let settings = Settings::all();
        let context = LintContext::new(&text[..8], &settings, Language::Django, None, false);
        let _ = context.source_offset(&text[4..12]);
    }
}
