//! The formatting engine: `markup_fmt` for the markup, with `malva` and `dprint-plugin-json`
//! for embedded CSS and JSON.

pub mod line_width;
pub mod panic;

use std::borrow::Cow;
use std::fmt::Debug;
use std::panic::UnwindSafe;
use std::path::{Path, PathBuf};

use djangofmt_syntax::{
    FORMAT_IGNORE_DIRECTIVES, FileIgnores, LEGACY_IGNORE_DIRECTIVE, Profile, dtl,
};
use tracing::{debug, warn};

use crate::line_width::{IndentWidth, LineLength, SelfClosing};
use crate::panic::catch_unwind;

/// Pre-built configuration for all formatters.
#[derive(Debug, Clone)]
pub struct FormatterConfig {
    /// Config for main HTML/Jinja formatter.
    pub markup: markup_fmt::config::FormatOptions,
    /// Config for CSS/SCSS formatter.
    pub malva: malva::config::FormatOptions,
    /// Config for JSON formatter.
    pub json: dprint_plugin_json::configuration::Configuration,
}

impl FormatterConfig {
    #[must_use]
    pub fn new(
        print_width: LineLength,
        indent_width: IndentWidth,
        custom_blocks: Option<Vec<String>>,
        html_void_self_closing: SelfClosing,
        preserve_unquoted_attrs: bool,
    ) -> Self {
        Self {
            markup: build_markup_options(
                print_width,
                indent_width,
                custom_blocks,
                html_void_self_closing,
                preserve_unquoted_attrs,
            ),
            malva: build_malva_config(indent_width),
            json: build_json_config(indent_width),
        }
    }
}

/// Build default `markup_fmt` options for HTML/Jinja formatting.
#[must_use]
pub fn build_markup_options(
    print_width: LineLength,
    indent_width: IndentWidth,
    custom_blocks: Option<Vec<String>>,
    html_void_self_closing: SelfClosing,
    preserve_unquoted_attrs: bool,
) -> markup_fmt::config::FormatOptions {
    markup_fmt::config::FormatOptions {
        layout: markup_fmt::config::LayoutOptions {
            print_width: print_width.into(),
            indent_width: indent_width.into(),
            ..markup_fmt::config::LayoutOptions::default()
        },
        language: markup_fmt::config::LanguageOptions {
            // HTML void elements should not be self-closing by default:
            // See https://developer.mozilla.org/en-US/docs/Glossary/Void_element#self-closing_tags
            // <br/> -> <br>
            html_void_self_closing: html_void_self_closing.into(),
            svg_self_closing: Some(true),
            mathml_self_closing: Some(true),
            html_normal_self_closing: Some(false),
            custom_blocks,
            preserve_unquoted_attrs,
            ignore_comment_directive: FORMAT_IGNORE_DIRECTIVES
                .iter()
                .map(ToString::to_string)
                .collect(),
            // Empty so markup_fmt's own default directive stays off.
            ignore_file_comment_directive: vec![],
            style_indent: true,
            script_indent: true,
            ..markup_fmt::config::LanguageOptions::default()
        },
    }
}

/// Build default `malva` options for CSS/SCSS/SASS/LESS formatting.
///
/// The print width is left out: each snippet gets the width `markup_fmt` has left for it.
fn build_malva_config(indent_width: IndentWidth) -> malva::config::FormatOptions {
    malva::config::FormatOptions {
        layout: malva::config::LayoutOptions {
            indent_width: indent_width.into(),
            ..malva::config::LayoutOptions::default()
        },
        language: malva::config::LanguageOptions {
            // Because markup_fmt uses DoubleQuotes
            quotes: malva::config::Quotes::AlwaysSingle,
            operator_linebreak: malva::config::OperatorLineBreak::Before,
            linebreak_in_pseudo_parens: true,
            declaration_order: Some(malva::config::DeclarationOrder::Smacss),
            keyframe_selector_notation: Some(malva::config::KeyframeSelectorNotation::Percentage),
            single_line_top_level_declarations: true,
            selector_override_comment_directive: "djangofmt-selector-override".into(),
            ignore_comment_directive: LEGACY_IGNORE_DIRECTIVE.into(),
            ..malva::config::LanguageOptions::default()
        },
    }
}

/// Like [`build_malva_config`], the line width is set per snippet.
fn build_json_config(
    indent_width: IndentWidth,
) -> dprint_plugin_json::configuration::Configuration {
    dprint_plugin_json::configuration::ConfigurationBuilder::new()
        .indent_width(indent_width.value())
        .build()
}

/// Format the given source code.
///
/// `path` only labels diagnostics, pass `None` when the source has no file behind it.
/// Returns `Ok(None)` when the file opts out via `file-ignore[format]`, or fails to parse under
/// `file-ignore[invalid-syntax]`.
pub fn format_text(
    source: &str,
    config: &FormatterConfig,
    profile: Profile,
    path: Option<&Path>,
) -> Result<Option<String>, markup_fmt::FormatError> {
    let ignores = FileIgnores::parse(source);
    if ignores.format {
        return Ok(None);
    }
    let result = markup_fmt::format_text(
        source,
        markup_fmt::Language::from(profile),
        &config.markup,
        |code, hints| {
            match hints.ext {
                "json" | "jsonc" => {
                    let fake_filename = PathBuf::from(format!("djangofmt_fmt_stdin.{}", hints.ext));
                    let mut json_config = config.json.clone();
                    json_config.line_width = u32::try_from(hints.print_width).unwrap_or(u32::MAX);
                    Ok(format_or_fallback("JSON", path, || {
                        dprint_plugin_json::format_text(&fake_filename, code, &json_config)
                            .map(|formatted| formatted.map_or(Cow::Borrowed(code), Cow::from))
                    })
                    .unwrap_or(Cow::Borrowed(code)))
                }
                "css" | "scss" | "sass" | "less" => {
                    let mut malva_config = config.malva.clone();
                    malva_config.layout.print_width = hints.print_width;

                    // malva can return nothing at all: `single_line_top_level_declarations` drops
                    // comments, and an unterminated `/*` swallows the sheet. Keep the source.
                    let Some(formatted_css) = format_or_fallback("CSS", path, || {
                        malva::format_text(code, malva::Syntax::Css, &malva_config)
                    })
                    .filter(|css| !css.trim().is_empty()) else {
                        return Ok(code.into());
                    };

                    // Workaround a bug in malva -> https://github.com/g-plane/malva/issues/44
                    // Tries to keep on formatting style attr on a single line like expected with
                    // single_line_top_level_declarations = true
                    if code.contains('{') {
                        Ok(formatted_css.into())
                    } else {
                        Ok(formatted_css
                            .lines()
                            .map(str::trim)
                            .collect::<Vec<_>>()
                            .join(" ")
                            .into())
                    }
                }
                // markup_fmt trims what these return and wraps it in one space on each side.
                "markup-fmt-jinja-stmt" if profile == Profile::Django => {
                    let body = code.trim_matches(dtl::is_space);
                    Ok(if is_single_spaced(body) {
                        code.into()
                    } else {
                        dtl::bits(body).join(" ").into()
                    })
                }
                "markup-fmt-jinja-expr" if profile == Profile::Django => {
                    let expr = code.trim_matches(dtl::is_space);
                    // Only whitespace around `|` can go, and an expression Django rejects stays verbatim.
                    Ok(
                        if has_spaced_pipe(expr)
                            && let Some(expression) = dtl::filter_expression(expr)
                        {
                            expression.to_string().into()
                        } else {
                            code.into()
                        },
                    )
                }
                _ => Ok(code.into()),
            }
        },
    );
    match result {
        // `file-ignore[invalid-syntax]` quarantines the file instead of reporting.
        Err(markup_fmt::FormatError::Syntax(_)) if ignores.invalid_syntax => Ok(None),
        other => other.map(Some),
    }
}

fn is_single_spaced(body: &str) -> bool {
    !body.contains("  ") && !body.chars().filter(|&c| c != ' ').any(dtl::is_space)
}

/// Whether whitespace touches a `|`, the only whitespace [`dtl::FilterExpression`] prints without.
fn has_spaced_pipe(expr: &str) -> bool {
    expr.match_indices('|').any(|(i, _)| {
        expr[..i].ends_with(dtl::is_space) || expr[i + 1..].starts_with(dtl::is_space)
    })
}

/// Run an embedded formatter, returning `None` when it fails or panics so the caller keeps its source.
fn format_or_fallback<T, E: Debug>(
    language: &str,
    path: Option<&Path>,
    format: impl FnOnce() -> Result<T, E> + UnwindSafe,
) -> Option<T> {
    match catch_unwind(format) {
        Ok(Ok(formatted)) => Some(formatted),
        Ok(Err(error)) => {
            debug!("Failed to format {language}, falling back to original code. Error: {error:?}");
            None
        }
        Err(err) => {
            // Re-raise under cargo-fuzz, the fallback would hide this bug from the fuzzer.
            if cfg!(fuzzing) {
                std::panic::resume_unwind(Box::new(err.to_string()));
            }
            let location = err
                .location
                .map_or_else(String::new, |location| format!(" at {location}"));
            warn!(
                "{}: the embedded {language} formatter panicked{location} ({}), leaving that snippet unformatted. Please report it at {}/issues",
                path.unwrap_or_else(|| Path::new("<source>")).display(),
                err.payload,
                env!("CARGO_PKG_REPOSITORY"),
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_or_fallback_returns_none_on_panic() {
        assert_eq!(
            format_or_fallback::<(), ()>("CSS", None, || panic!("boom")),
            None
        );
    }
}
