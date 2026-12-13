use crate::ExitStatus;
use crate::args::CheckCommand;
use crate::commands::check::{CheckRun, Source, check_source};
use crate::config::resolve_profile;
use crate::error::Result;
use crate::fs::normalize_path;
use crate::pyproject::load_pyproject_from_cwd;
use crate::resolver::{ResolvedDiscoveryConfig, is_force_excluded};

/// Run the linter over a single template, read from `stdin`.
pub fn check_stdin(cli: &CheckCommand) -> Result<ExitStatus> {
    // Normalize to an absolute path so it lines up with the discovered files
    // that `per-file-ignores` globs are anchored against.
    let normalized_filename = cli.stdin_filename.as_deref().map(normalize_path);
    let (pyproject, project_root) = load_pyproject_from_cwd()?;
    let discovery_config =
        ResolvedDiscoveryConfig::new(&cli.file_selection, &pyproject, &project_root);
    let run = CheckRun::new(cli, &pyproject, &discovery_config.project_root)?;

    // If force-exclude matches the (virtual) stdin filename, leave it alone: `--fix`
    // parrots stdin to stdout unchanged so editors don't trip on excluded files.
    if let Some(filename) = &normalized_filename
        && is_force_excluded(filename, &discovery_config)?
    {
        if run.fix.is_some() {
            super::echo_stdin()?;
        }
        return Ok(ExitStatus::Success);
    }

    let settings = run.settings_for(normalized_filename.as_ref());
    let stdin_filename = normalized_filename.as_deref();
    let profile = resolve_profile(cli.template.profile, pyproject.profile, stdin_filename);
    let outcome = super::catch_file_panic(stdin_filename, || {
        check_source(
            Source::Stdin(stdin_filename),
            profile,
            &settings,
            &run.custom_blocks,
            run.fix,
        )
    });
    let (results, errors) = match outcome {
        Ok(result) => (vec![result], Vec::new()),
        Err(err) => (Vec::new(), vec![*err]),
    };
    Ok(run.report(&results, errors))
}
