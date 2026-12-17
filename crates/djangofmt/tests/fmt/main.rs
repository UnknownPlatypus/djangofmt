#[path = "../common/mod.rs"]
mod common;

use common::build_settings;
use djangofmt::args::FormatCommand;
use djangofmt::commands::format::formatter_options_from_args;
use djangofmt::editorconfig::EditorconfigSettings;
use djangofmt::pyproject::PyprojectSettings;
use djangofmt_formatter::{FormatterConfig, format_text};
use djangofmt_syntax::Profile;
use insta::{assert_snapshot, glob};
use std::{collections::BTreeMap, fs, path::Path};

#[test]
fn fmt_snapshot() {
    glob!("**/*.{html,jinja}", |path| {
        let input = fs::read_to_string(path).unwrap();

        let options = fs::read_to_string(path.with_file_name("config.toml"))
            .map(|config_file| {
                toml::from_str::<BTreeMap<String, PyprojectSettings>>(&config_file).unwrap()
            })
            .ok();

        if let Some(options) = options {
            for (option_name, pyproject) in options {
                let config = FormatterConfig::new(formatter_options_from_args(
                    &FormatCommand::default(),
                    &pyproject,
                    &EditorconfigSettings::default(),
                ));
                let output = run_format_test(path, &input, &config);
                build_settings(path).bind(|| {
                    let name = path.file_stem().unwrap().to_str().unwrap();
                    assert_snapshot!(format!("{name}.{option_name}"), output);
                });
            }
        } else {
            let config = FormatterConfig::default();
            let output = run_format_test(path, &input, &config);
            build_settings(path).bind(|| {
                let name = path.file_stem().unwrap().to_str().unwrap();
                assert_snapshot!(name, output);
            });
        }
    });
}

fn run_format_test(path: &Path, input: &str, config: &FormatterConfig) -> String {
    let profile = Profile::from_path(path).unwrap_or_default();

    let output = format_text(input, config, profile, Some(path))
        .map_err(|err| format!("failed to format '{}': {:?}", path.display(), err))
        .expect("Failed to format text in test")
        .unwrap_or_else(|| input.to_string());
    // Stability test: format the output again and ensure it's the same
    let regression_format = format_text(&output, config, profile, Some(path))
        .map_err(|err| {
            format!(
                "syntax error in stability test '{}': {:?}",
                path.display(),
                err
            )
        })
        .expect("Failed to format text in stability test")
        .unwrap_or_else(|| input.to_string());

    similar_asserts::assert_eq!(
        &output,
        &regression_format,
        "'{}' format is unstable",
        path.display()
    );

    output
}
