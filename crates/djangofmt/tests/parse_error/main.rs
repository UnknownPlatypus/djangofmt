#[path = "../common/mod.rs"]
mod common;

use common::build_settings;
use djangofmt_formatter::{FormatterConfig, format_text};
use djangofmt_syntax::{ParseError, Profile, graphical_handler};
use insta::{assert_snapshot, glob};
use miette::GraphicalTheme;
use std::{fs, path};

#[test]
fn parse_error_snapshot() {
    let pattern = "**/*.html";
    glob!(pattern, |path| {
        let input = fs::read_to_string(path).unwrap();
        let error_output = run_parse_error_test(path, &input);
        build_settings(path).bind(|| {
            let name = path.file_stem().unwrap().to_str().unwrap();
            assert_snapshot!(name, error_output);
        });
    });
}

fn run_parse_error_test(path: &path::Path, input: &str) -> String {
    let config = FormatterConfig::default();
    // Use just the filename for display to avoid absolute paths in snapshots
    let display_path = path.file_name().unwrap_or_default().to_string_lossy();

    match format_text(input, &config, Profile::Django, None) {
        Ok(_) => format!("Expected parse error for '{display_path}' but formatting succeeded"),
        Err(err) => {
            let err = ParseError::new(&display_path, input.to_string(), &err);
            render_miette_error(&err)
        }
    }
}

fn render_miette_error(error: &dyn miette::Diagnostic) -> String {
    let mut output = String::new();
    let handler = graphical_handler(GraphicalTheme::unicode_nocolor());
    handler
        .render_report(&mut output, error)
        .expect("Failed to render report");
    output
}
