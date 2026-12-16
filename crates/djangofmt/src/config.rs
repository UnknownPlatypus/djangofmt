//! Option resolution: merging CLI arguments, `pyproject.toml` settings and defaults.
//!
//! Precedence is always CLI > pyproject > default; [`resolve_profile`] extends
//! it with file-extension inference.

use std::path::Path;

use djangofmt_lint::LintConfiguration;
use djangofmt_syntax::Profile;

use crate::args::CheckCommand;
use crate::pyproject::{
    EndblockLabelOptions, LintSettings, UnsafeJsInterpolationOptions,
    UnsortedTailwindClassesOptions,
};

/// Collapse a `--flag` / `--no-flag` pair into an optional bool.
#[must_use]
pub fn resolve_bool_arg(yes: bool, no: bool) -> Option<bool> {
    match (yes, no) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        (false, false) => None,
        (..) => unreachable!("Clap should make this impossible"),
    }
}

/// Resolve the template profile for a file.
///
/// Precedence: CLI > pyproject > file extension > default (Django).
#[must_use]
pub fn resolve_profile(
    cli: Option<Profile>,
    pyproject: Option<Profile>,
    path: Option<&Path>,
) -> Profile {
    cli.or(pyproject)
        .or_else(|| path.and_then(Profile::from_path))
        .unwrap_or_default()
}

/// Merge the CLI lint flags with `[tool.djangofmt.lint]` into a [`LintConfiguration`].
#[must_use]
pub fn resolve_lint_configuration(
    args: &CheckCommand,
    lint: Option<&LintSettings>,
) -> LintConfiguration {
    let cli = &args.rule_selection;
    let select = cli
        .select
        .clone()
        .or_else(|| lint.and_then(|l| l.select.clone()));
    let ignore = cli
        .ignore
        .clone()
        .or_else(|| lint.and_then(|l| l.ignore.clone()))
        .unwrap_or_default();
    let preview = resolve_bool_arg(cli.preview, cli.no_preview)
        .or_else(|| lint.and_then(|l| l.preview))
        .unwrap_or(false);
    let target_version = args
        .target_version
        .or_else(|| lint.and_then(|l| l.target_version));
    // Per-rule config is pyproject-only, it has no CLI flags.
    let endblock_label = lint
        .and_then(|l| l.endblock_label.clone())
        .map_or_default(EndblockLabelOptions::into_settings);
    let unsafe_js_interpolation = lint
        .and_then(|l| l.unsafe_js_interpolation.clone())
        .map_or_default(UnsafeJsInterpolationOptions::into_settings);
    let unsorted_tailwind_classes = lint
        .and_then(|l| l.unsorted_tailwind_classes.clone())
        .map_or_default(UnsortedTailwindClassesOptions::into_settings);

    LintConfiguration {
        select,
        ignore,
        preview,
        target_version,
        endblock_label,
        unsafe_js_interpolation,
        unsorted_tailwind_classes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_precedence() {
        let jinja_path = Some(Path::new("t.jinja"));
        // CLI beats everything.
        assert_eq!(
            resolve_profile(Some(Profile::Django), Some(Profile::Jinja), jinja_path),
            Profile::Django
        );
        // pyproject beats the file extension.
        assert_eq!(
            resolve_profile(None, Some(Profile::Django), jinja_path),
            Profile::Django
        );
        // The extension is used when nothing is configured.
        assert_eq!(resolve_profile(None, None, jinja_path), Profile::Jinja);
        // Django is the default.
        assert_eq!(resolve_profile(None, None, None), Profile::Django);
    }
}
