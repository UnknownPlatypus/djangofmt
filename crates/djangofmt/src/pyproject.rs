use djangofmt_lint::{DjangoVersion, RuleSelector, endblock_label, unsorted_tailwind_classes};
use djangofmt_macros::OptionsMetadata;
use djangofmt_syntax::Profile;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use tracing::debug;

use crate::args::OutputFormat;
use crate::django_requirement::infer_target_version;
use crate::error::{Error, Result};
use djangofmt_formatter::line_width::{IndentWidth, LineLength, SelfClosing};

/// Options shared by the formatter (`djangofmt`) and the linter (`djangofmt check`).
#[derive(Debug, Default, Deserialize, PartialEq, Eq, OptionsMetadata)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct PyprojectSettings {
    /// The line length the formatter should fit code into when possible.
    #[option(default = "120", value_type = "int", example = "line-length = 88")]
    pub line_length: Option<LineLength>,

    /// The number of spaces per indentation level.
    #[option(default = "4", value_type = "int", example = "indent-width = 2")]
    pub indent_width: Option<IndentWidth>,

    /// The template language to parse. Defaults to the file extension when unset
    /// (`.html` is Django, `.jinja`/`.jinja2`/`.j2` are Jinja).
    #[option(
        default = r#""django""#,
        value_type = r#""django" | "jinja""#,
        example = r#"profile = "jinja""#
    )]
    pub profile: Option<Profile>,

    /// Names of custom block tags to treat as paired blocks, so their content is indented
    /// instead of left untouched.
    #[option(
        default = "[]",
        value_type = "list[str]",
        example = r#"custom-blocks = ["cache", "spaceless"]"#
    )]
    pub custom_blocks: Option<Vec<String>>,

    /// Whether void HTML elements are written self-closing (`<br />`) or not (`<br>`).
    /// `unchanged` keeps whatever the source uses.
    #[option(
        default = r#""never""#,
        value_type = r#""never" | "always" | "unchanged""#,
        example = r#"html-void-self-closing = "always""#
    )]
    pub html_void_self_closing: Option<SelfClosing>,

    /// Whether to leave unquoted attribute values (e.g. `prop=True`) as-is instead of quoting
    /// them. Useful for template syntaxes that assign non-string values through attributes.
    ///
    /// **Deprecated**, to be removed in djangofmt 2.0: in the `django` profile, unquoted values
    /// on [Cotton](https://django-cotton.com) components (`c-*`) are now preserved automatically.
    #[option(
        default = "false",
        value_type = "bool",
        example = "preserve-unquoted-attrs = true"
    )]
    pub preserve_unquoted_attrs: Option<bool>,

    /// File and directory patterns to exclude from discovery, replacing the default excludes.
    ///
    /// A pattern without `/` (e.g. `node_modules`) excludes any file or directory with that
    /// name at any depth; a pattern with `/` (e.g. `templates/vendor`) is a glob anchored at
    /// the project root (the `pyproject.toml` directory), where `*` also crosses `/`.
    #[option(
        default = r#"[".bzr", ".direnv", ".eggs", ".git", ".git-rewrite", ".hg", ".mypy_cache", ".nox", ".pants.d", ".pytype", ".ruff_cache", ".svn", ".tox", ".venv", "__pypackages__", "_build", "buck-out", "dist", "node_modules", "venv"]"#,
        value_type = "list[str]",
        example = r#"exclude = ["generated"]"#
    )]
    pub exclude: Option<Vec<String>>,

    /// File and directory patterns to exclude in addition to the default excludes.
    #[option(
        default = "[]",
        value_type = "list[str]",
        example = r#"extend-exclude = ["templates/vendor"]"#
    )]
    pub extend_exclude: Option<Vec<String>>,

    /// File patterns to format and lint, replacing the default includes.
    ///
    /// Globs are anchored at the project root like `exclude` and matched against a file's
    /// full path, where `*` also crosses `/` (so `*.html` matches at any depth).
    #[option(
        default = r#"["*.html", "*.jinja", "*.jinja2", "*.j2"]"#,
        value_type = "list[str]",
        example = r#"include = ["*.html"]"#
    )]
    pub include: Option<Vec<String>>,

    /// File patterns to format and lint in addition to the default includes.
    #[option(
        default = "[]",
        value_type = "list[str]",
        example = r#"extend-include = ["*.djhtml"]"#
    )]
    pub extend_include: Option<Vec<String>>,

    /// Whether to skip files ignored by `.gitignore`, `.ignore` and friends when discovering files.
    #[option(
        default = "true",
        value_type = "bool",
        example = "respect-gitignore = false"
    )]
    pub respect_gitignore: Option<bool>,

    /// Whether to apply `exclude` patterns to files passed on the command line too. Useful when
    /// running under pre-commit, which passes every changed file explicitly.
    #[option(
        default = "false",
        value_type = "bool",
        example = "force-exclude = true"
    )]
    pub force_exclude: Option<bool>,

    #[option_group]
    pub lint: Option<LintSettings>,
}

/// Options for the `check` command.
#[derive(Debug, Default, Deserialize, PartialEq, Eq, OptionsMetadata)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct LintSettings {
    /// Rules and categories to enable, e.g. `category:all`, `category:correctness` or a rule name.
    /// `category:default` is every category except `pedantic`.
    #[option(
        default = r#"["category:default"]"#,
        value_type = "list[RuleSelector]",
        example = r#"select = ["category:default", "unsorted-tailwind-classes"]"#
    )]
    pub select: Option<Vec<RuleSelector>>,

    /// Rules and categories to disable. A more specific selector always wins, regardless of order.
    #[option(
        default = "[]",
        value_type = "list[RuleSelector]",
        example = r#"ignore = ["category:style"]"#
    )]
    pub ignore: Option<Vec<RuleSelector>>,

    /// Whether to enable rules that are still in preview.
    #[option(default = "false", value_type = "bool", example = "preview = true")]
    pub preview: Option<bool>,

    /// The Django version the templates target, as a `major.minor` string.
    ///
    /// When unset, it comes from the minimum supported Django version in the `[project] dependencies`
    /// of the `pyproject.toml` in use, or of the nearest one above it that requires Django.
    /// Rules that depend on it stay disabled until it is known.
    #[option(
        default = "null",
        value_type = "str",
        example = r#"target-version = "5.2""#
    )]
    pub target_version: Option<DjangoVersion>,

    /// Whether to apply safe fixes automatically.
    #[option(default = "false", value_type = "bool", example = "fix = true")]
    pub fix: Option<bool>,

    /// Whether to include unsafe fixes when applying with `fix`. Without `fix`, diagnostics from
    /// unsafe fixes are still reported as fixable.
    #[option(
        default = "false",
        value_type = "bool",
        example = "unsafe-fixes = true"
    )]
    pub unsafe_fixes: Option<bool>,

    /// Whether to list per-rule fix counts after applying fixes.
    #[option(default = "false", value_type = "bool", example = "show-fixes = true")]
    pub show_fixes: Option<bool>,

    /// How diagnostics are rendered.
    #[option(
        default = r#""full""#,
        value_type = r#""full" | "concise""#,
        example = r#"output-format = "concise""#
    )]
    pub output_format: Option<OutputFormat>,

    /// Rules to disable for files matching a glob pattern, relative to the `pyproject.toml`
    /// directory.
    #[option(
        default = "{}",
        value_type = "dict[str, list[RuleSelector]]",
        scope = "per-file-ignores",
        example = r#""templates/admin/*.html" = ["missing-img-alt"]"#
    )]
    pub per_file_ignores: Option<BTreeMap<String, Vec<RuleSelector>>>,

    #[option_group]
    pub endblock_label: Option<EndblockLabelOptions>,

    #[option_group]
    pub unsorted_tailwind_classes: Option<UnsortedTailwindClassesOptions>,
}

/// Options for the [`endblock-label`](rules/endblock-label.md) rule.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq, OptionsMetadata)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct EndblockLabelOptions {
    /// The `custom-blocks` entries whose end tag, like `{% endblock %}`, takes an optional label
    /// repeating the opening tag's single argument. Only list a tag whose end tag accepts both
    /// `{% endtag %}` and `{% endtag NAME %}`; a tag requiring or rejecting the label breaks once
    /// the fix is applied.
    #[option(
        default = "[]",
        value_type = "list[str]",
        example = r#"custom-blocks = ["stage", "flatblock"]"#
    )]
    pub custom_blocks: Option<Vec<String>>,
}

impl EndblockLabelOptions {
    #[must_use]
    pub fn into_settings(self) -> endblock_label::Settings {
        endblock_label::Settings {
            custom_blocks: self.custom_blocks.unwrap_or_default(),
        }
    }
}

/// Options for the [`unsorted-tailwind-classes`](rules/unsorted-tailwind-classes.md) rule.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq, OptionsMetadata)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct UnsortedTailwindClassesOptions {
    /// The Tailwind prefix your utilities are configured with. Without it, prefixed utilities are
    /// treated as unknown classes and left unsorted.
    #[option(
        default = "null",
        value_type = "str",
        example = r#"prefix = "tw-"  # Tailwind v3; use "tw:" for v4"#
    )]
    pub prefix: Option<String>,
}

impl UnsortedTailwindClassesOptions {
    #[must_use]
    pub fn into_settings(self) -> unsorted_tailwind_classes::Settings {
        unsorted_tailwind_classes::Settings {
            prefix: self.prefix,
        }
    }
}

#[derive(Deserialize, Debug)]
struct PyProject {
    tool: Option<Tool>,
}

/// The string entries of `[project] dependencies`, ignoring anything shaped differently.
fn project_dependencies(project: Option<&toml::Value>) -> impl Iterator<Item = &str> {
    project
        .and_then(|project| project.get("dependencies"))
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
}

#[derive(Deserialize, Debug)]
struct Tool {
    #[serde(default)]
    djangofmt: Option<PyprojectSettings>,
}

fn parse_pyproject_toml(path: &Path) -> Result<PyProject> {
    let content = fs::read_to_string(path)
        .map_err(|err| Error::Resolve(format!("Failed to read {}: {err}", path.display())))?;
    toml::from_str(&content)
        .map_err(|err| Error::Resolve(format!("Failed to parse {}: {err}", path.display())))
}

/// Return `true` if a `pyproject.toml` contains a `[tool.djangofmt]` section.
fn djangofmt_enabled(path: &Path) -> Result<bool> {
    let pyproject = parse_pyproject_toml(path)?;
    Ok(pyproject.tool.and_then(|tool| tool.djangofmt).is_some())
}

/// Find the nearest `pyproject.toml` with a `[tool.djangofmt]` section.
fn find_settings_toml(path: &Path) -> Result<Option<PathBuf>> {
    for directory in path.ancestors() {
        let pyproject_toml = directory.join("pyproject.toml");
        if pyproject_toml.is_file() && djangofmt_enabled(&pyproject_toml)? {
            return Ok(Some(pyproject_toml));
        }
    }
    Ok(None)
}

/// Infer `target-version` from the nearest `pyproject.toml` with a usable `django` requirement.
///
/// Read untyped, so that invalid djangofmt settings in a file not in use don't hide its requirement.
fn find_fallback_target_version(path: &Path) -> Option<DjangoVersion> {
    path.ancestors().find_map(|directory| {
        let content = fs::read_to_string(directory.join("pyproject.toml")).ok()?;
        let pyproject: toml::Table = toml::from_str(&content).ok()?;
        infer_target_version(project_dependencies(pyproject.get("project")))
    })
}

/// Load the `[tool.djangofmt]` settings of a `pyproject.toml`.
fn load_options(path: &Path) -> Result<PyprojectSettings> {
    let pyproject = parse_pyproject_toml(path)?;
    Ok(pyproject
        .tool
        .and_then(|tool| tool.djangofmt)
        .unwrap_or_default())
}

/// Load `pyproject.toml` settings rooted at the current working directory,
/// falling back to defaults if the cwd can't be determined.
pub fn load_pyproject_from_cwd() -> Result<(PyprojectSettings, PathBuf)> {
    resolve(crate::fs::get_cwd())
}

/// Resolve the settings for `start_path`, and the directory anchoring path-relative config:
/// the one of the `pyproject.toml` in use, or `start_path` when no file configures djangofmt.
fn resolve(start_path: &Path) -> Result<(PyprojectSettings, PathBuf)> {
    let (mut settings, root) = if let Some(pyproject) = find_settings_toml(start_path)? {
        debug!("Using configuration file at: {}", pyproject.display());
        let root = pyproject.parent().unwrap_or(start_path);
        (load_options(&pyproject)?, root.to_path_buf())
    } else {
        debug!("Using djangofmt default settings");
        (PyprojectSettings::default(), start_path.to_path_buf())
    };

    // Guarded so a miss never runs `get_or_insert_default` and invents an empty lint table.
    if settings
        .lint
        .as_ref()
        .is_none_or(|lint| lint.target_version.is_none())
        && let Some(version) = find_fallback_target_version(&root)
    {
        debug!("Inferred target-version {version} from the `django` requirement");
        settings.lint.get_or_insert_default().target_version = Some(version);
    }
    Ok((settings, root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Project;
    use rstest::rstest;

    fn resolve_pyproject_toml(content: &str) -> Result<PyprojectSettings> {
        let project = Project::new().file("pyproject.toml", content);
        resolve(project.path()).map(|(settings, _)| settings)
    }

    #[test]
    fn load_options_from_complete_pyproject_toml() {
        let project = Project::new().file(
            "pyproject.toml",
            "
            [tool.djangofmt]
            line-length=200
            indent-width=4
            custom-blocks=['foo', 'bar']
            profile='django'
            html-void-self-closing='always'
            ",
        );
        let result = load_options(&project.join("pyproject.toml")).unwrap();
        assert_eq!(
            result,
            PyprojectSettings {
                line_length: Some(LineLength::try_from(200u16).unwrap()),
                indent_width: Some(IndentWidth::try_from(4u8).unwrap()),
                custom_blocks: Some(vec!["foo".to_string(), "bar".to_string()]),
                profile: Some(Profile::Django),
                html_void_self_closing: Some(SelfClosing::Always),
                ..Default::default()
            }
        );
    }

    #[test]
    fn every_cli_flag_is_a_pyproject_option() {
        use crate::options_metadata::OptionsMetadata;
        use clap::CommandFactory;

        const CLI_ONLY: [&str; 6] = [
            "check",
            "help",
            "quiet",
            "stdin-filename",
            "verbose",
            "version",
        ];
        let format = crate::args::Args::command();
        let check = format
            .find_subcommand("check")
            .expect("`check` subcommand")
            .clone();
        let flags = |command: &clap::Command, prefix: &'static str| {
            command
                .get_arguments()
                .filter_map(clap::Arg::get_long)
                .filter(|flag| !flag.starts_with("no-") && !CLI_ONLY.contains(flag))
                .map(move |flag| (prefix, flag.to_owned()))
                .collect::<Vec<_>>()
        };
        let options = PyprojectSettings::metadata();
        let missing: Vec<String> = flags(&format, "")
            .into_iter()
            .chain(flags(&check, "lint."))
            .filter(|(prefix, flag)| {
                !options.contains(&format!("{prefix}{flag}")) && !options.contains(flag)
            })
            .map(|(_, flag)| format!("--{flag}"))
            .collect();
        assert!(
            missing.is_empty(),
            "add {missing:?} to `PyprojectSettings`/`LintSettings`, resolved with the CLI flag taking precedence"
        );
    }

    #[test]
    fn resolve_returns_default_when_no_pyproject_toml() {
        let project = Project::new();
        let (result, _) = resolve(project.path()).unwrap();
        assert_eq!(result, PyprojectSettings::default());
    }

    #[test]
    fn load_options_returns_default_when_empty_pyproject_toml() {
        let project = Project::new().file("pyproject.toml", "");
        let result = load_options(&project.join("pyproject.toml")).unwrap();
        assert_eq!(result, PyprojectSettings::default());
    }

    #[test]
    fn resolve_skips_a_pyproject_toml_without_a_djangofmt_table() {
        let project = Project::new()
            .file("pyproject.toml", "[tool.djangofmt]\nindent-width = 2\n")
            .file(
                "app/pyproject.toml",
                "[project]\ndependencies = [\"django>=4.2\"]\n",
            );
        let (settings, root) = resolve(&project.join("app")).unwrap();
        // The skipped file does not feed the `target-version` inference either.
        assert_eq!(
            settings,
            PyprojectSettings {
                indent_width: Some(IndentWidth::try_from(2u8).unwrap()),
                ..Default::default()
            }
        );
        assert_eq!(root, project.path());
    }

    #[rstest]
    #[case::unconfigured("[project]\nname = \"app\"\n", "app/templates")]
    #[case::configured("[tool.djangofmt]\n", "app")]
    fn resolve_infers_target_version_past_a_pyproject_toml_without_django(
        #[case] app_pyproject: &str,
        #[case] expected_root: &str,
    ) {
        let project = Project::new()
            .file(
                "pyproject.toml",
                "[project]\ndependencies = [\"django>=4.2\"]\n",
            )
            .file("app/pyproject.toml", app_pyproject)
            .dir("app/templates");
        let (settings, root) = resolve(&project.join("app/templates")).unwrap();
        assert_eq!(
            settings.lint.and_then(|lint| lint.target_version),
            Some(DjangoVersion::new(4, 2))
        );
        assert_eq!(root, project.join(expected_root));
    }

    #[test]
    fn resolve_infers_target_version_from_a_parent_with_invalid_settings() {
        let project = Project::new()
            .file(
                "pyproject.toml",
                "[project]\ndependencies = [\"django>=4.2\"]\n[tool.djangofmt]\nunknown = 1\n",
            )
            .file("app/pyproject.toml", "[tool.djangofmt]\n");
        let (settings, _) = resolve(&project.join("app")).unwrap();
        assert_eq!(
            settings.lint.and_then(|lint| lint.target_version),
            Some(DjangoVersion::new(4, 2))
        );
    }

    /// The configured parent proves the broken file is reported, not skipped.
    #[rstest]
    #[case(b"\xff", "Failed to read")]
    #[case(b"[project", "Failed to parse")]
    fn resolve_reports_a_broken_pyproject_toml(#[case] content: &[u8], #[case] message: &str) {
        let project = Project::new()
            .file("pyproject.toml", "[tool.djangofmt]\n")
            .dir("app");
        let path = project.join("app").join("pyproject.toml");
        fs::write(&path, content).unwrap();
        let err = resolve(&project.join("app")).unwrap_err();
        assert!(
            err.to_string()
                .starts_with(&format!("{message} {}", path.display()))
        );
    }

    #[rstest]
    #[case("[tool.djangofmt]\nunknown-option = 100")]
    #[case("[tool.djangofmt]\nline-length = 0")]
    #[case("[tool.djangofmt]\nline-length = 321")]
    #[case("[tool.djangofmt]\nindent-width = 0")]
    #[case("[tool.djangofmt]\nindent-width = 17")]
    #[case("[tool.djangofmt.lint]\ntarget-version = \"5\"")]
    #[case("[tool.djangofmt.lint]\nselect = [\"not-a-real-rule\"]")]
    #[case("[tool.djangofmt.lint.unsorted-tailwind-classes]\nunknown-key = 1")]
    fn test_load_options_errors_on_invalid_toml(#[case] content: &str) {
        // Invalid config (including unknown lint selectors) must fail fast rather
        // than silently falling back to defaults.
        resolve_pyproject_toml(content).unwrap_err();
    }

    #[test]
    fn load_options_with_file_selection_fields() {
        let content = r#"
        [tool.djangofmt]
        line-length = 120
        exclude = [".git", ".venv"]
        extend-exclude = ["vendor"]
        include = ["*.html"]
        extend-include = ["*.djhtml"]
        respect-gitignore = false
    "#;
        let result = resolve_pyproject_toml(content).unwrap();
        assert_eq!(
            result,
            PyprojectSettings {
                line_length: Some(LineLength::try_from(120u16).unwrap()),
                exclude: Some(vec![".git".to_string(), ".venv".to_string()]),
                extend_exclude: Some(vec!["vendor".to_string()]),
                include: Some(vec!["*.html".to_string()]),
                extend_include: Some(vec!["*.djhtml".to_string()]),
                respect_gitignore: Some(false),
                ..Default::default()
            }
        );
    }

    #[test]
    fn load_preserve_unquoted_attrs() {
        let content = "
[tool.djangofmt]
preserve-unquoted-attrs = true
";
        let result = resolve_pyproject_toml(content).unwrap();
        assert_eq!(
            result,
            PyprojectSettings {
                preserve_unquoted_attrs: Some(true),
                ..Default::default()
            }
        );
    }

    #[test]
    fn load_fix_flags() {
        let content = "
[tool.djangofmt.lint]
fix = true
unsafe-fixes = true
show-fixes = true
";
        let result = resolve_pyproject_toml(content).unwrap();
        assert_eq!(
            result,
            PyprojectSettings {
                lint: Some(LintSettings {
                    fix: Some(true),
                    unsafe_fixes: Some(true),
                    show_fixes: Some(true),
                    ..Default::default()
                }),
                ..Default::default()
            }
        );
    }

    #[test]
    fn load_lint_unsorted_tailwind_classes_prefix() {
        let content = r#"
[tool.djangofmt.lint.unsorted-tailwind-classes]
prefix = "tw-"
"#;
        let result = resolve_pyproject_toml(content).unwrap();
        assert_eq!(
            result,
            PyprojectSettings {
                lint: Some(LintSettings {
                    unsorted_tailwind_classes: Some(UnsortedTailwindClassesOptions {
                        prefix: Some("tw-".to_string()),
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }
        );
    }

    #[test]
    fn load_lint_options() {
        use djangofmt_lint::{Rule, RuleCategory};

        let content = r#"
[tool.djangofmt.lint]
select = ["category:all"]
ignore = ["category:style", "missing-img-alt"]
preview = true
target-version = "5.2"
"#;
        let result = resolve_pyproject_toml(content).unwrap();
        assert_eq!(
            result,
            PyprojectSettings {
                lint: Some(LintSettings {
                    select: Some(vec![RuleSelector::All]),
                    ignore: Some(vec![
                        RuleSelector::Category(RuleCategory::Style),
                        RuleSelector::Rule(Rule::MissingImgAlt)
                    ]),
                    preview: Some(true),
                    target_version: Some(DjangoVersion::new(5, 2)),
                    ..Default::default()
                }),
                ..Default::default()
            }
        );
    }

    #[rstest]
    #[case::inferred_from_dependencies(
        "[project]\ndependencies = [\"django>=4.2\"]",
        Some(DjangoVersion::new(4, 2))
    )]
    #[case::explicit_key_wins(
        "[project]\ndependencies = [\"django>=4.2\"]\n[tool.djangofmt.lint]\ntarget-version = \"5.0\"",
        Some(DjangoVersion::new(5, 0))
    )]
    #[case::non_string_entries_are_skipped(
        "[project]\ndependencies = [{ name = \"django\" }, \"django>=5.1\"]",
        Some(DjangoVersion::new(5, 1))
    )]
    fn test_target_version_is_inferred(
        #[case] content: &str,
        #[case] expected: Option<DjangoVersion>,
    ) {
        let result = resolve_pyproject_toml(content).unwrap();
        assert_eq!(result.lint.and_then(|lint| lint.target_version), expected);
    }

    #[rstest]
    #[case::no_django_requirement("[project]\ndependencies = [\"requests>=2\"]")]
    #[case::dependencies_is_not_a_list("[project]\ndependencies = \"django>=4.2\"")]
    #[case::project_is_not_a_table("project = \"nonsense\"")]
    fn test_an_uninferrable_target_version_leaves_the_settings_untouched(#[case] content: &str) {
        let result = resolve_pyproject_toml(content).unwrap();
        assert_eq!(result, PyprojectSettings::default());
    }

    #[test]
    fn load_lint_per_file_ignores() {
        use djangofmt_lint::Rule;

        let content = r#"
[tool.djangofmt.lint.per-file-ignores]
"templates/admin/*.html" = ["missing-img-alt"]
"#;
        let result = resolve_pyproject_toml(content).unwrap();
        let per_file = result.lint.unwrap().per_file_ignores.unwrap();
        assert_eq!(
            per_file.get("templates/admin/*.html"),
            Some(&vec![RuleSelector::Rule(Rule::MissingImgAlt)])
        );
    }
}
