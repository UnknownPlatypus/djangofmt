use insta_cmd::{assert_cmd_snapshot, get_cargo_bin};
use rstest::rstest;
use std::process::Command;

#[path = "../src/test_support.rs"]
mod test_support;
use test_support::Project;

fn cli() -> Command {
    Command::new(get_cargo_bin("djangofmt"))
}

/// Like [`assert_cmd_snapshot!`] but redacts the leading directory of `.html` paths
/// (i.e. the per-run `TempDir` prefix in miette diagnostics).
macro_rules! assert_cmd_snapshot_tmpdir {
    ($cmd:expr, @$snapshot:literal $(,)?) => {
        insta::with_settings!(
            { filters => vec![(r"[^\s\[]+[/\\](\w+\.html)", "[TMP]/$1")] },
            { assert_cmd_snapshot!($cmd, @$snapshot) }
        )
    };
}

// ── Format subcommand ────────────────────────────────────────────────

#[test]
fn format_single_file() {
    let project = Project::new().file("test.html", "<div   class=\"foo\"  >\n</div>\n");
    assert_cmd_snapshot!(cli().arg(project.join("test.html")), @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    1 file reformatted !
    ");
    assert_eq!(project.read("test.html"), "<div class=\"foo\"></div>\n");
}

#[test]
fn format_file_with_ignore_directive() {
    let original = "<!-- djangofmt:ignore -->\n<div   class=\"foo\"  ></div>\n";
    let project = Project::new().file("test.html", original);
    assert_cmd_snapshot!(cli().arg(project.join("test.html")), @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    1 file skipped !
    ");
    assert_eq!(project.read("test.html"), original);
}

#[test]
fn format_nonexistent_file() {
    assert_cmd_snapshot!(cli().arg("/nonexistent/path.html"), @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    djangofmt failed
      Error: Path does not exist: /nonexistent/path.html
    ");
}

#[test]
fn format_directories() {
    let project = Project::new()
        .file("a/a.html", "<div   ></div>\n")
        .file("b/b.html", "<span   ></span>\n");
    assert_cmd_snapshot!(cli().arg(project.join("a")).arg(project.join("b")), @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    2 files reformatted !
    ");
}

#[test]
fn format_infers_jinja_profile_from_extension() {
    // `verbatim` is only raw for django, so a `.jinja` file gets its content formatted.
    let project = Project::new().file("page.jinja", "{% verbatim %}{{   x   }}{% endverbatim %}\n");
    assert_cmd_snapshot!(cli().arg(project.join("page.jinja")), @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    1 file reformatted !
    ");
    assert_eq!(
        project.read("page.jinja"),
        "{% verbatim %}{{ x }}{% endverbatim %}\n"
    );
}

#[test]
fn format_check_reports_without_writing() {
    let original = "<div   class=\"foo\"  >\n</div>\n";
    let project = Project::new().file("test.html", original);
    assert_cmd_snapshot!(cli().current_dir(project.path()).args(["--check", "."]), @"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
    Would reformat: test.html
    1 file would be reformatted !
    ");
    assert_eq!(project.read("test.html"), original);
}

#[test]
fn format_check_formatted_file_exits_zero() {
    let project = Project::new().file("test.html", "<div class=\"foo\"></div>\n");
    assert_cmd_snapshot!(cli().current_dir(project.path()).args(["--check", "."]), @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    1 file already formatted !
    ");
}

#[test]
fn format_quiet() {
    let project = Project::new().file("test.html", "<div   ></div>\n");
    assert_cmd_snapshot!(cli().arg("-q").arg(project.join("test.html")), @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    ");
}

#[test]
fn format_verbose_logs_debug_messages() {
    let project = Project::new().file("test.html", "<div></div>\n");
    let output = cli()
        .arg("-v")
        .arg(project.join("test.html"))
        .output()
        .unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("DEBUG djangofmt::commands::format Formatted 1 files in"));
}

#[test]
fn format_file_parse_error_exits_2() {
    let project = Project::new().file("test.html", "<div   class=\"foo\"  >");
    assert_cmd_snapshot_tmpdir!(cli().arg(project.join("test.html")), @r#"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----

      × expected close tag for opening tag <div>
       ╭─[[TMP]/test.html:1:2]
     1 │ <div   class="foo"  >
       ·  ─┬─
       ·   ╰── here
       ╰────
      help: If a `</div>` does exist, it must live in the same block as the
            opening tag.
            https://unknownplatypus.github.io/djangofmt/docs/known-limitations/#conditional-openclose-tags

    Couldn't format 1 files!
    "#);
}

#[test]
fn no_color_beats_force_color() {
    let project = Project::new().file("test.html", "<div>");
    let output = cli()
        .arg(project.join("test.html"))
        .env("FORCE_COLOR", "1")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("expected close tag"), "{stderr}");
    assert!(!stderr.contains('\x1b'), "{stderr}");
}

#[test]
fn clicolor_zero_disables_color_on_a_color_terminal() {
    let project = Project::new().file("test.html", "<div>");
    let output = cli()
        .arg(project.join("test.html"))
        .env("IGNORE_IS_TERMINAL", "1")
        .env("TERM", "xterm-256color")
        .env("CLICOLOR", "0")
        .env_remove("FORCE_COLOR")
        .env_remove("CLICOLOR_FORCE")
        .env_remove("NO_COLOR")
        .env_remove("NO_GRAPHICS")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("expected close tag"), "{stderr}");
    assert!(!stderr.contains('\x1b'), "{stderr}");
}

#[test]
fn empty_force_color_beats_clicolor_zero() {
    let project = Project::new().file("test.html", "<div>");
    let output = cli()
        .arg(project.join("test.html"))
        .env("CLICOLOR", "0")
        .env("FORCE_COLOR", "")
        .env_remove("NO_COLOR")
        .env_remove("NO_GRAPHICS")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains('\x1b'), "{stderr}");
}

// ── Format from stdin ────────────────────────────────────────────────

#[test]
fn format_stdin_dash_sentinel() {
    assert_cmd_snapshot!(
        cli().arg("-").pass_stdin("<div   class=\"foo\"  ></div>\n"),
        @r#"
    success: true
    exit_code: 0
    ----- stdout -----
    <div class="foo"></div>

    ----- stderr -----
    "#);
}

#[test]
fn format_stdin_with_filename_html() {
    assert_cmd_snapshot!(
        cli()
            .args(["--stdin-filename", "foo.html"])
            .pass_stdin("<div   class=\"foo\"  ></div>\n"),
        @r#"
    success: true
    exit_code: 0
    ----- stdout -----
    <div class="foo"></div>

    ----- stderr -----
    "#);
}

#[test]
fn format_stdin_pyproject_profile_beats_extension() {
    // Same precedence as the file path (CLI > pyproject > extension): the configured
    // django profile wins over `.jinja` and keeps `{% verbatim %}` content raw.
    let project = Project::new().file("pyproject.toml", "[tool.djangofmt]\nprofile = \"django\"\n");
    assert_cmd_snapshot!(
        cli()
            .current_dir(project.path())
            .args(["--stdin-filename", "foo.jinja"])
            .pass_stdin("{% verbatim %}{{   x   }}{% endverbatim %}\n"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    {% verbatim %}{{   x   }}{% endverbatim %}

    ----- stderr -----
    ");
}

#[test]
fn format_stdin_with_filename_infers_jinja_profile() {
    // `verbatim` is not a raw block for jinja, so its content gets formatted — while the
    // django profile keeps it untouched — proving the profile was inferred from `.jinja`.
    assert_cmd_snapshot!(
        cli()
            .args(["--stdin-filename", "foo.jinja"])
            .pass_stdin("{% verbatim %}{{   x   }}{% endverbatim %}\n"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    {% verbatim %}{{ x }}{% endverbatim %}

    ----- stderr -----
    ");
}

#[test]
fn format_stdin_check_reports_through_exit_code() {
    assert_cmd_snapshot!(
        cli()
            .args(["--check", "-"])
            .pass_stdin("<div   class=\"foo\"  ></div>\n"),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
    ");
}

#[test]
fn format_stdin_ignore_directive() {
    let source = "<!-- djangofmt:ignore -->\n<div   class=\"foo\"  ></div>\n";
    assert_cmd_snapshot!(
        cli().arg("-").pass_stdin(source),
        @r#"
    success: true
    exit_code: 0
    ----- stdout -----
    <!-- djangofmt:ignore -->
    <div   class="foo"  ></div>

    ----- stderr -----
    "#);
}

#[test]
fn format_stdin_parse_error_exits_2() {
    // A generic parse error has no specific hint: the skip-file one shows instead.
    assert_cmd_snapshot!(
        cli().arg("-").pass_stdin("<div id=></div>"),
        @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----

      × expected attribute value
       ╭─[-:1:9]
     1 │ <div id=></div>
       ·         ▲
       ·         ╰── here
       ╰────
      help: Add `{# djangofmt: file-ignore[invalid-syntax] #}` at the top of
            this file, or list it in `extend-exclude`, to skip it.
    ");
}

#[test]
fn format_stdin_force_exclude_parrots_input() {
    let source = "<div   class=\"foo\"  ></div>\n";
    assert_cmd_snapshot!(
        cli()
            .args([
                "--force-exclude",
                "--extend-exclude",
                "foo.html",
                "--stdin-filename",
                "foo.html",
            ])
            .pass_stdin(source),
        @r#"
    success: true
    exit_code: 0
    ----- stdout -----
    <div   class="foo"  ></div>

    ----- stderr -----
    "#);
}

#[test]
fn format_cli_exclude_is_relative_to_the_cwd() {
    let unformatted = "<div   class=\"a\"></div>\n";
    // The brackets check that the cwd is matched literally, not as a glob.
    let project = Project::new()
        .file(
            "pyproject.toml",
            "[tool.djangofmt]\nextend-exclude = [\"*/templates/generated\"]\n",
        )
        .file("app[1]/templates/a.html", unformatted)
        .file("app[1]/templates/generated/g.html", unformatted)
        .file("app[1]/templates/legacy/l.html", unformatted)
        .file("app[1]/templates/vendor/v.html", unformatted);
    // `--exclude` covers `/`, this one the native separator.
    let legacy = ["templates", "legacy"].join(std::path::MAIN_SEPARATOR_STR);
    assert_cmd_snapshot_tmpdir!(
        cli()
            .current_dir(project.join("app[1]"))
            .args(["--check", "--exclude", "templates/vendor", "--extend-exclude", &legacy, "."]),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
    Would reformat: [TMP]/a.html
    1 file would be reformatted !
    ");
}

#[test]
fn format_stdin_extra_file_warns_but_uses_stdin() {
    // When --stdin-filename is set, any other file path is ignored with a warning.
    assert_cmd_snapshot!(
        cli()
            .args(["--stdin-filename", "stream.html"])
            .arg("on_disk.html")
            .pass_stdin("<div   class=\"foo\"  ></div>\n"),
        @r#"
    success: true
    exit_code: 0
    ----- stdout -----
    <div class="foo"></div>

    ----- stderr -----
    Ignoring file on_disk.html in favor of standard input.
    "#);
}

#[test]
fn format_pyproject_overrides_editorconfig() {
    let project = Project::new()
        .file(
            ".editorconfig",
            "root = true\n\n[*]\nindent_size = 2\nmax_line_length = 40\n",
        )
        .file("pyproject.toml", "[tool.djangofmt]\nindent-width = 8\n")
        .file(
            "test.html",
            "<div class=\"alpha beta gamma delta epsilon\"><span>hello world</span></div>\n",
        );
    assert_cmd_snapshot!(cli().current_dir(project.path()).arg("test.html"), @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    1 file reformatted !
    ");
    assert_eq!(
        project.read("test.html"),
        "<div class=\"alpha beta gamma delta epsilon\">\n        <span>hello world</span>\n</div>\n"
    );
}

#[test]
fn format_warns_on_deprecated_preserve_unquoted_attrs() {
    let project = Project::new()
        .file(
            "pyproject.toml",
            "[tool.djangofmt]\npreserve-unquoted-attrs = true\n",
        )
        .file("test.html", "<div class=foo></div>\n");
    assert_cmd_snapshot!(cli().current_dir(project.path()).arg("test.html"), @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    `preserve-unquoted-attrs` is deprecated and will be removed in djangofmt 2.0. Unquoted values on Cotton components (`c-*`) are now preserved automatically.
    1 file left unchanged !
    ");

    // The CLI flags are deprecated too, whichever way they point.
    let project = Project::new().file("test.html", "<div class=foo></div>\n");
    assert_cmd_snapshot!(
        cli()
            .current_dir(project.path())
            .args(["--no-preserve-unquoted-attrs", "test.html"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    `preserve-unquoted-attrs` is deprecated and will be removed in djangofmt 2.0. Unquoted values on Cotton components (`c-*`) are now preserved automatically.
    1 file reformatted !
    "
    );
}

#[test]
fn check_clean_file() {
    let project = Project::new().file("test.html", "<form method=\"post\"></form>\n");
    assert_cmd_snapshot!(cli().arg("check").arg(project.join("test.html")), @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    All checks passed!
    ");
}

#[test]
fn check_file_with_lint_error() {
    let project = Project::new().file("test.html", "<form method=\"put\"></form>\n");
    assert_cmd_snapshot_tmpdir!(cli().arg("check").arg(project.join("test.html")), @r#"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
      × Invalid value `put` for attribute `method`
       ╭─[[TMP]/test.html:1:15]
     1 │ <form method="put"></form>
       ·               ─┬─
       ·                ╰── here
       ╰────
      help: Use one of: dialog, get, post

    Found 1 errors.
    "#);
}

#[test]
fn check_concise_output_format() {
    let project = Project::new()
        .file(
            "test.html",
            "<form method=\"put\"></form>\n{% blocktranslate %}Hello{% endblocktranslate %}\n",
        )
        .file("unparsable.html", "<div>\n");
    assert_cmd_snapshot_tmpdir!(
        cli().args(["check", "--output-format", "concise"]).arg(project.path()),
        @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    [TMP]/unparsable.html:1:2: expected close tag for opening tag <div>
    Couldn't check 1 files!
    [TMP]/test.html:1:15: invalid-attr-value Invalid value `put` for attribute `method`
    [TMP]/test.html:2:3: untrimmed-blocktranslate [*] Missing `trimmed` on `{% blocktranslate %}`
    Found 2 errors. [*] 1 fixable with the --fix option.
    ");
}

#[test]
fn check_fixable_file_without_fix() {
    let original = "{% blocktranslate %}Hello{% endblocktranslate %}\n";
    let project = Project::new().file("test.html", original);
    assert_cmd_snapshot_tmpdir!(cli().arg("check").arg(project.join("test.html")), @"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
      × Missing `trimmed` on `{% blocktranslate %}`
       ╭─[[TMP]/test.html:1:3]
     1 │ {% blocktranslate %}Hello{% endblocktranslate %}
       ·   ────────┬───────
       ·           ╰── here
       ╰────
      help: Add `trimmed` to the opening tag

    Found 1 errors. [*] 1 fixable with the --fix option.
    ");
    // Ensure we didn't apply anything without --fix.
    assert_eq!(project.read("test.html"), original);
}

#[test]
fn check_fixable_file_with_fix() {
    let project = Project::new().file(
        "test.html",
        "{% blocktranslate %}Hello{% endblocktranslate %}\n",
    );
    assert_cmd_snapshot!(cli().args(["check", "--fix"]).arg(project.join("test.html")), @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    Found 1 errors (1 fixed, 0 remaining).
    ");
    // Ensure file was mutated.
    assert_eq!(
        project.read("test.html"),
        "{% blocktranslate trimmed %}Hello{% endblocktranslate %}\n"
    );
}

#[test]
fn check_unsafe_fixes_are_opt_in() {
    // Nothing is applied without `--fix`, so `--show-fixes` has nothing to list.
    let project = Project::new().file("test.html", "<a href=\"http://example.com\">x</a>\n");
    assert_cmd_snapshot_tmpdir!(
        cli()
            .args(["check", "--show-fixes", "--output-format", "concise"])
            .arg(project.join("test.html")),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
    [TMP]/test.html:1:10: use-https Avoid `http://` URLs in `href`
    Found 1 errors. (1 hidden fixes can be enabled with --unsafe-fixes)
    "
    );
    assert_cmd_snapshot!(cli().args(["check", "--fix", "--unsafe-fixes"]).arg(project.join("test.html")), @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    Found 1 errors (1 fixed, 0 remaining).
    ");
    assert_eq!(
        project.read("test.html"),
        "<a href=\"https://example.com\">x</a>\n"
    );
}

#[rstest]
#[case(
    "3.0",
    "{% load i18n %}\n{% trans \"Hi\" %}{# #}{% blocktrans trimmed with name=user.name %}Hi {{ name }}{% endblocktrans %}\n"
)]
#[case(
    "3.1",
    "{% load i18n %}\n{% translate \"Hi\" %}{# #}{% blocktranslate trimmed with name=user.name %}Hi {{ name }}{% endblocktranslate %}\n"
)]
fn check_fix_names_translation_tags_for_the_target_version(
    #[case] version: &str,
    #[case] expected: &str,
) {
    let project = Project::new().file("test.html", "Hi{# #}Hi {{ user.name }}\n");
    let output = cli()
        .args(["check", "--fix", "--unsafe-fixes", "--preview"])
        .args(["--select", "untranslated-text", "--target-version", version])
        .arg(project.join("test.html"))
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(project.read("test.html"), expected);
}

// ── Check from stdin ─────────────────────────────────────────────────

#[test]
fn check_stdin_with_filename_reports_diagnostics() {
    assert_cmd_snapshot!(
        cli()
            .args(["check", "--output-format", "concise", "--stdin-filename", "foo.html"])
            .pass_stdin("<img src=\"logo.png\">\n"),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
    foo.html:1:2: missing-img-alt Missing `alt` attribute on `<img>`
    Found 1 errors.
    "
    );
}

#[test]
fn check_stdin_fix_writes_source_to_stdout() {
    assert_cmd_snapshot!(
        cli()
            .args(["check", "--fix", "-"])
            .pass_stdin("{% blocktranslate %}Hello{% endblocktranslate %}\n"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    {% blocktranslate trimmed %}Hello{% endblocktranslate %}

    ----- stderr -----
    Found 1 errors (1 fixed, 0 remaining).
    "
    );
}

#[test]
fn check_stdin_fix_echoes_unparsable_input() {
    assert_cmd_snapshot!(
        cli()
            .args(["check", "--fix", "--output-format", "concise", "-"])
            .pass_stdin("<div>\n"),
        @"
    success: false
    exit_code: 2
    ----- stdout -----
    <div>

    ----- stderr -----
    -:1:2: expected close tag for opening tag <div>
    Couldn't check 1 files!
    "
    );
}

#[test]
fn check_stdin_force_exclude_parrots_input() {
    assert_cmd_snapshot!(
        cli()
            .args([
                "check",
                "--fix",
                "--force-exclude",
                "--extend-exclude",
                "foo.html",
                "--stdin-filename",
                "foo.html",
            ])
            .pass_stdin("<img src=\"logo.png\">\n"),
        @r#"
    success: true
    exit_code: 0
    ----- stdout -----
    <img src="logo.png">

    ----- stderr -----
    "#
    );
}

#[test]
fn check_passes_file_path_to_path_aware_rules() {
    // `same-file-partial-include` only fires when the checked file's path reaches the rule:
    // cover both the report path (`lint_source`) and the fix path (`lint_fix`).
    let project = Project::new().file(
        "app/page.html",
        "{% partialdef nav %}<a>Home</a>{% endpartialdef %}\n{% include \"app/page.html#nav\" %}\n",
    );
    let args = ["check", "--select", "same-file-partial-include"];
    assert_cmd_snapshot_tmpdir!(
        cli().args(args).args(["--output-format", "concise"]).arg(project.join("app/page.html")),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
    [TMP]/page.html:2:1: same-file-partial-include [*] Same-file partial `nav` rendered via `{% include %}`
    Found 1 errors. [*] 1 fixable with the --fix option.
    "
    );
    assert_cmd_snapshot!(cli().args(args).arg("--fix").arg(project.join("app/page.html")), @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    Found 1 errors (1 fixed, 0 remaining).
    ");
    assert_eq!(
        project.read("app/page.html"),
        "{% partialdef nav %}<a>Home</a>{% endpartialdef %}\n{% partial nav %}\n"
    );
}

#[test]
fn check_warns_on_preview_rule_without_preview() {
    assert_cmd_snapshot!(
        cli()
            .args(["check", "--select", "django-url-pattern", "-"])
            .pass_stdin("<div></div>\n"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    rule `django-url-pattern` is in preview and was skipped; enable it with `--preview`
    All checks passed!
    "
    );
}

#[test]
fn check_gates_version_specific_rules_on_target_version() {
    // `deprecated-static-library` needs Django >= 2.1 and `redundant-json-script-id` >= 4.1;
    // without a target version both stay off.
    let project = Project::new().file(
        "test.html",
        "{% load staticfiles %}\n{{ value|json_script:\"\" }}\n",
    );
    let run = |version: Option<&str>| {
        let mut command = cli();
        command.args([
            "check",
            "--select",
            "deprecated-static-library,redundant-json-script-id",
            "--output-format",
            "concise",
        ]);
        if let Some(version) = version {
            command.args(["--target-version", version]);
        }
        command.arg(project.join("test.html"));
        command
    };

    assert_cmd_snapshot!(run(None), @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    All checks passed!
    ");
    assert_cmd_snapshot!(run(Some("2.0")), @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    All checks passed!
    ");
    assert_cmd_snapshot_tmpdir!(run(Some("2.1")), @"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
    [TMP]/test.html:1:9: deprecated-static-library [*] Deprecated template library `staticfiles`
    Found 1 errors. [*] 1 fixable with the --fix option.
    ");
    assert_cmd_snapshot_tmpdir!(run(Some("4.0")), @"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
    [TMP]/test.html:1:9: deprecated-static-library [*] Deprecated template library `staticfiles`
    Found 1 errors. [*] 1 fixable with the --fix option.
    ");
    assert_cmd_snapshot_tmpdir!(run(Some("4.1")), @"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
    [TMP]/test.html:1:9: deprecated-static-library [*] Deprecated template library `staticfiles`
    [TMP]/test.html:2:21: redundant-json-script-id [*] Redundant empty element id passed to `json_script`
    Found 2 errors. [*] 2 fixable with the --fix option.
    ");
}

#[test]
fn check_fixable_file_with_show_fixes() {
    // `clean.html` has nothing fixed, so it is left out of the list.
    let project = Project::new().file("clean.html", "<p></p>\n").file(
        "test.html",
        "{% blocktranslate %}Hello{% endblocktranslate %}\n",
    );
    assert_cmd_snapshot_tmpdir!(
        cli().args(["check", "--fix", "--show-fixes"]).arg(project.path()),
        @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    Found 1 errors (1 fixed, 0 remaining).
    Fixed 1 errors:
    - [TMP]/test.html:
        1 × untrimmed-blocktranslate (Add trimmed)
    ");
}

#[test]
fn check_hides_parse_errors_of_files_that_opted_out() {
    let project = Project::new()
        .file(
            "bracketed.html",
            "{# djangofmt: file-ignore[invalid-syntax] #}\n<div id=>\n</div>\n",
        )
        .file(
            "legacy.html",
            "{# djangofmt: ignore #}\n<div id=>\n</div>\n",
        );
    assert_cmd_snapshot_tmpdir!(cli().arg("check").arg(project.path()), @"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
      × Deprecated ignore comment
       ╭─[[TMP]/legacy.html:1:1]
     1 │ {# djangofmt: ignore #}
       · ───────────┬───────────
       ·            ╰── here
     2 │ <div id=>
       ╰────
      help: Write it as `{# djangofmt: file-ignore[invalid-syntax] #}` instead

    Found 1 errors. [*] 1 fixable with the --fix option.
    1 file skipped !
    ");
}

#[test]
fn check_malformed_file_with_fix_surfaces_parse_error() {
    let project = Project::new().file("test.html", "{% if x %}\n  unclosed\n");
    assert_cmd_snapshot_tmpdir!(cli().args(["check", "--fix"]).arg(project.join("test.html")), @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----

      × unclosed {% if %} block.
       ╭─[[TMP]/test.html:1:4]
     1 │ {% if x %}
       ·    ─┬
       ·     ╰── here
     2 │   unclosed
       ╰────
      help: Check for invalid HTML syntax inside the block that might prevent
            finding the end tag.

    Couldn't check 1 files!
    ");
}

#[test]
fn check_respects_pyproject_custom_blocks() {
    // `check` must parse with the same custom blocks as `format`: without them
    // this unclosed `{% stage %}` is two flat tags and silently passes.
    let project = Project::new()
        .file(
            "pyproject.toml",
            "[tool.djangofmt]\ncustom-blocks = [\"stage\"]\n",
        )
        .file("test.html", "{% stage %}\n<p>hi</p>\n");
    assert_cmd_snapshot!(cli().current_dir(project.path()).args(["check", "test.html"]), @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----

      × unclosed {% stage %} block.
       ╭─[test.html:1:4]
     1 │ {% stage %}
       ·    ──┬──
       ·      ╰── here
     2 │ <p>hi</p>
       ╰────
      help: Check for invalid HTML syntax inside the block that might prevent
            finding the end tag.

    Couldn't check 1 files!
    ");
}

#[test]
fn check_respects_pyproject_per_file_ignores() {
    // Same violation in both files: the glob must silence it in `legacy/` only.
    let violation = "<form method=\"put\"></form>\n";
    let project = Project::new()
        .file(
            "pyproject.toml",
            "[tool.djangofmt.lint.per-file-ignores]\n\"legacy/*\" = [\"invalid-attr-value\"]\n",
        )
        .file("legacy/old.html", violation)
        .file("new.html", violation);
    assert_cmd_snapshot!(cli().current_dir(project.path()).args(["check", "."]), @r#"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
      × Invalid value `put` for attribute `method`
       ╭─[new.html:1:15]
     1 │ <form method="put"></form>
       ·               ─┬─
       ·                ╰── here
       ╰────
      help: Use one of: dialog, get, post

    Found 1 errors.
    "#);

    // Globs anchor at the `pyproject.toml` directory, not the cwd: `legacy/*` keeps
    // matching when djangofmt runs from inside `legacy/`.
    assert_cmd_snapshot_tmpdir!(cli().current_dir(project.join("legacy")).args(["check", ".."]), @r#"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
      × Invalid value `put` for attribute `method`
       ╭─[[TMP]/new.html:1:15]
     1 │ <form method="put"></form>
       ·               ─┬─
       ·                ╰── here
       ╰────
      help: Use one of: dialog, get, post

    Found 1 errors.
    "#);

    // A relative `--stdin-filename` is normalized to project root.
    assert_cmd_snapshot!(
        cli()
            .current_dir(project.path())
            .args(["check", "--stdin-filename", "legacy/old.html"])
            .pass_stdin(violation),
        @"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    All checks passed!
    "
    );
}

#[test]
fn check_respects_pyproject_rule_settings() {
    // `tw-` classes only get sorted once the rule knows the prefix.
    let project = Project::new()
        .file(
            "pyproject.toml",
            "[tool.djangofmt.lint]\nselect = [\"unsorted-tailwind-classes\"]\n\n\
             [tool.djangofmt.lint.unsorted-tailwind-classes]\nprefix = \"tw-\"\n",
        )
        .file("test.html", "<div class=\"tw-p-4 tw-flex\"></div>\n");
    assert_cmd_snapshot!(
        cli()
            .current_dir(project.path())
            .args(["check", "--output-format", "concise", "test.html"]),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
    test.html:1:13: unsorted-tailwind-classes [*] Unsorted Tailwind CSS classes
    Found 1 errors. [*] 1 fixable with the --fix option.
    "
    );
}

#[test]
fn check_endblock_label_custom_block_must_be_parsed() {
    let project = Project::new()
        .file(
            "pyproject.toml",
            "[tool.djangofmt.lint.endblock-label]\ncustom-blocks = [\"stage\"]\n",
        )
        .file("test.html", "<p>Hi</p>\n");
    assert_cmd_snapshot!(cli().current_dir(project.path()).args(["check", "test.html"]), @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    djangofmt failed
      Error: `lint.endblock-label.custom-blocks` lists `stage`, which is not in `custom-blocks`
    ");
}

// ── Argument parsing ─────────────────────────────────────────────────

#[test]
fn format_args_before_a_subcommand_are_rejected() {
    assert_cmd_snapshot!(cli().args(["--exclude", "vendor", "check", "."]), @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    error: format options and paths cannot precede a subcommand, pass them after it

    Usage: djangofmt [OPTIONS] [FILES]...
           djangofmt [OPTIONS] [FILES]... <COMMAND>

    For more information, try '--help'.
    ");
}

#[test]
fn cli_help() {
    // clap takes the usage name from argv[0], `djangofmt.exe` on Windows.
    let mut settings = insta::Settings::clone_current();
    settings.add_filter(r"djangofmt\.exe", "djangofmt");
    let _bound = settings.bind_to_scope();
    assert_cmd_snapshot!(cli().arg("--help"), @"
    success: true
    exit_code: 0
    ----- stdout -----
    A fast, HTML aware, Django template formatter and linter, written in Rust.

    Usage: djangofmt [OPTIONS] [FILES]...
           djangofmt [OPTIONS] [FILES]... <COMMAND>

    Commands:
      check
              Check files for lint errors
      help
              Print this message or the help of the given subcommand(s)

    Arguments:
      [FILES]...
              List of files or directories to format

    Options:
          --stdin-filename <PATH>
              The name of the file when passing it through stdin

          --line-length <LINE_LENGTH>
              Set the line-length [default: 120]

          --indent-width <INDENT_WIDTH>
              Set the indent width [default: 4]

          --profile <PROFILE>
              Template language profile to use [default: django]
              
              [possible values: django, jinja]

          --custom-blocks <BLOCK_NAMES>
              Comma-separated list of custom block name to enable

          --html-void-self-closing <HTML_VOID_SELF_CLOSING>
              Self-closing style for void HTML elements (e.g. <br> vs <br />) [default: never]

              Possible values:
              - never:     Never use self-closing syntax
              - always:    Always use self-closing syntax
              - unchanged: Keep existing style as-is

          --check
              Avoid writing any formatted files back; instead, exit with a non-zero status code if any
              files would have been modified, and zero otherwise

      -h, --help
              Print help (see a summary with '-h')

      -V, --version
              Print version

    File selection:
          --exclude <FILE_PATTERN>
              List of file path patterns to exclude, relative to the working directory. If provided,
              replaces the default excludes

          --extend-exclude <FILE_PATTERN>
              List of file path patterns to add to the excluded paths, relative to the working directory

          --respect-gitignore
              Respect `.gitignore` files when discovering files. Use `--no-respect-gitignore` to disable

          --force-exclude
              Enforce exclusions, even for paths passed to djangofmt directly on the command-line. Use
              `--no-force-exclude` to disable

    Log levels:
      -v, --verbose
              Enable verbose logging

      -q, --quiet
              Disable all logging

    ----- stderr -----
    ");
}

#[test]
fn cli_invalid_line_length() {
    assert_cmd_snapshot!(cli().args(["--line-length", "321", "test.html"]), @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    error: invalid value '321' for '--line-length <LINE_LENGTH>': line-length must be between 1 and 320 (got 321)

    For more information, try '--help'.
    ");
}

#[test]
fn cli_invalid_target_version() {
    assert_cmd_snapshot!(cli().args(["check", "--target-version", "5", "test.html"]), @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    error: invalid value '5' for '--target-version <VERSION>': target-version must be a `major.minor` version (got `5`)

    For more information, try '--help'.
    ");
}

#[test]
fn cli_invalid_indent_width() {
    assert_cmd_snapshot!(cli().args(["--indent-width", "17", "test.html"]), @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    error: invalid value '17' for '--indent-width <INDENT_WIDTH>': indent-width must be between 1 and 16 (got 17)

    For more information, try '--help'.
    ");
}
