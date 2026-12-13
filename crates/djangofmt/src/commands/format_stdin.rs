use std::io::{Read, Write, stdin, stdout};
use std::path::Path;

use djangofmt_syntax::{ParseError, Profile};
use tracing::error;

use crate::ExitStatus;
use crate::args::FormatCommand;
use djangofmt_formatter::{FormatterConfig, format_text};

use crate::commands::format::{FormatResult, formatter_config_from_args, warn_deprecated_options};
use crate::config::resolve_profile;
use crate::editorconfig;
use crate::error::{CommandError, Result, path_display};
use crate::fs::normalize_path;
use crate::pyproject::load_pyproject_from_cwd;
use crate::resolver::{ResolvedDiscoveryConfig, is_force_excluded};

/// Run the formatter over a single file, read from `stdin`.
pub fn format_stdin(cli: &FormatCommand) -> Result<ExitStatus> {
    let stdin_filename = cli.stdin_filename.as_deref();
    let (pyproject, project_root) = load_pyproject_from_cwd()?;
    warn_deprecated_options(cli, &pyproject);
    let discovery_config =
        ResolvedDiscoveryConfig::new(&cli.file_selection, &pyproject, &project_root);

    // If force-exclude matches the (virtual) stdin filename, parrot stdin to
    // stdout unchanged so editors don't trip on excluded files.
    if let Some(filename) = stdin_filename
        && is_force_excluded(&normalize_path(filename), &discovery_config)?
    {
        if !cli.check {
            super::echo_stdin()?;
        }
        return Ok(ExitStatus::Success);
    }

    let profile = resolve_profile(cli.template.profile, pyproject.profile, stdin_filename);
    let editorconfig = editorconfig::load_editorconfig_from_cwd();
    let settings = editorconfig::resolve_editorconfig(
        editorconfig.as_ref(),
        stdin_filename.unwrap_or_else(|| Path::new("")),
    );
    let config = formatter_config_from_args(cli, &pyproject, &settings);

    match super::catch_file_panic(stdin_filename, || {
        format_source_code(stdin_filename, &config, profile, cli.check)
    }) {
        Ok(FormatResult::Formatted) if cli.check => Ok(ExitStatus::Failure),
        Ok(_) => Ok(ExitStatus::Success),
        Err(err) => {
            error!("{:?}", miette::Report::new(*err));
            Ok(ExitStatus::Error)
        }
    }
}

fn format_source_code(
    path: Option<&Path>,
    config: &FormatterConfig,
    profile: Profile,
    check: bool,
) -> std::result::Result<FormatResult, Box<CommandError>> {
    let mut source = String::new();
    stdin()
        .lock()
        .read_to_string(&mut source)
        .map_err(|err| CommandError::Read(path.map(Path::to_path_buf), err))?;

    let formatted = match format_text(&source, config, profile, path) {
        Ok(f) => f,
        Err(err) => {
            let err = ParseError::new(path_display(path), source, &err);
            return Err(Box::new(CommandError::Parse(
                path.map(Path::to_path_buf),
                err,
            )));
        }
    };

    let output = formatted.as_deref().unwrap_or(&source);

    // Check mode answers through the exit code only, so nothing is echoed back.
    if !check {
        stdout()
            .lock()
            .write_all(output.as_bytes())
            .map_err(|err| CommandError::Write(path.map(Path::to_path_buf), err))?;
    }
    Ok(match formatted {
        None => FormatResult::Skipped,
        Some(formatted) if formatted == source => FormatResult::Unchanged,
        Some(_) => FormatResult::Formatted,
    })
}
