use std::fs;
use std::io::{self, Write as _};
use std::panic::UnwindSafe;
use std::path::{Path, PathBuf};

use djangofmt_syntax::ParseError;
use markup_fmt::FormatError;
use tracing::{error, warn};

use crate::STDIN_SENTINEL;
use crate::args::{FileSelectionArgs, OutputFormat};
use crate::error::{CommandError, Result, path_display};
use crate::fs::normalize_path;
use crate::pyproject::{PyprojectSettings, load_pyproject_from_cwd};
use crate::resolver::{ResolvedDiscoveryConfig, is_force_excluded, resolve_files};

pub mod check;
pub mod format;

pub(crate) type SourceResult<T> = std::result::Result<T, Box<CommandError>>;

/// Resolved inputs for a command: discovered files, standard input, or force-excluded stdin.
pub(crate) enum CommandInput {
    Files(Vec<PathBuf>),
    /// Standard input, with its normalized `--stdin-filename` when provided.
    Stdin(Option<PathBuf>),
    /// `--stdin-filename` matched `--force-exclude`; commands skip it and parrot stdin when writing.
    ExcludedStdin,
}

/// Shared preamble of `format` and `check`: loads pyproject settings and resolves files or stdin.
pub(crate) struct ResolvedCommand {
    pub pyproject: PyprojectSettings,
    pub input: CommandInput,
    /// Directory of the nearest `pyproject.toml` (or the cwd), anchoring path-relative config.
    pub project_root: PathBuf,
}

pub(crate) fn resolve_command(
    files: &[PathBuf],
    stdin_filename: Option<&Path>,
    file_selection: &FileSelectionArgs,
) -> Result<ResolvedCommand> {
    let use_stdin = is_stdin(files, stdin_filename);
    let (pyproject, project_root) = load_pyproject_from_cwd()?;
    let discovery_config = ResolvedDiscoveryConfig::new(file_selection, &pyproject, &project_root);

    let input = if use_stdin {
        // Normalize to an absolute path so `.editorconfig`, `per-file-ignores`,
        // and diagnostics see the same path shape as discovered files.
        let path = stdin_filename.map(normalize_path);
        if let Some(filename) = path.as_deref()
            && is_force_excluded(filename, &discovery_config)?
        {
            CommandInput::ExcludedStdin
        } else {
            CommandInput::Stdin(path)
        }
    } else {
        CommandInput::Files(resolve_files(files, &discovery_config)?)
    };

    Ok(ResolvedCommand {
        pyproject,
        input,
        project_root,
    })
}

/// Returns true if the command should read from standard input.
fn is_stdin(files: &[PathBuf], stdin_filename: Option<&Path>) -> bool {
    let stdin_sentinel = Path::new(STDIN_SENTINEL);

    // If the user provided a `--stdin-filename`, always read from standard input.
    if stdin_filename.is_some() {
        if let Some(file) = files.iter().find(|file| file.as_path() != stdin_sentinel) {
            warn!(
                "Ignoring file {} in favor of standard input.",
                file.display()
            );
        }
        return true;
    }

    let [file] = files else {
        return false;
    };
    file == stdin_sentinel
}

/// Copy standard input to standard output unchanged, used when stdin is force-excluded.
pub(crate) fn parrot_stdin() -> Result<()> {
    io::copy(&mut io::stdin().lock(), &mut io::stdout().lock())?;
    Ok(())
}

/// Where a template is read from, and where its updated text is written back to.
#[derive(Clone, Copy)]
pub(crate) enum Source<'a> {
    File(&'a Path),
    /// Standard input, named through `--stdin-filename` when provided.
    Stdin(Option<&'a Path>),
}

impl<'a> Source<'a> {
    pub(crate) const fn path(self) -> Option<&'a Path> {
        match self {
            Self::File(path) => Some(path),
            Self::Stdin(path) => path,
        }
    }

    fn owned_path(self) -> Option<PathBuf> {
        self.path().map(Path::to_path_buf)
    }

    pub(crate) fn read(self) -> SourceResult<String> {
        match self {
            Self::File(path) => fs::read_to_string(path),
            Self::Stdin(_) => io::read_to_string(io::stdin().lock()),
        }
        .map_err(|err| CommandError::Read(self.owned_path(), err).into())
    }

    pub(crate) fn write(self, content: &str) -> SourceResult<()> {
        match self {
            Self::File(path) => fs::write(path, content),
            Self::Stdin(_) => io::stdout().lock().write_all(content.as_bytes()),
        }
        .map_err(|err| CommandError::Write(self.owned_path(), err).into())
    }

    pub(crate) fn parse_error(self, source: String, err: &FormatError) -> Box<CommandError> {
        Box::new(CommandError::Parse(
            self.owned_path(),
            ParseError::new(path_display(self.path()), source, err),
        ))
    }

    /// Run a per-source task, converting a panic into a [`CommandError::Panic`] so the run survives it.
    pub(crate) fn catch_panic<T>(
        self,
        f: impl FnOnce() -> SourceResult<T> + UnwindSafe,
    ) -> SourceResult<T> {
        djangofmt_formatter::panic::catch_unwind(f).unwrap_or_else(|error| {
            Err(Box::new(CommandError::Panic(
                self.owned_path(),
                Box::new(error),
            )))
        })
    }
}

/// Log a single per-source error in the requested output format.
pub(crate) fn report_error(err: CommandError, output_format: OutputFormat) {
    match output_format {
        OutputFormat::Full => error!("{:?}", miette::Report::new(err)),
        OutputFormat::Concise => error!("{}", err.concise()),
    }
}

/// Log each error as a report, and return the count.
/// `verb` fills the summary line, e.g. "Couldn't format N files!".
///
/// Errors come in the resolved files' sorted order, which rayon keeps.
pub(crate) fn report_errors(
    errors: Vec<CommandError>,
    verb: &str,
    output_format: OutputFormat,
) -> usize {
    let count = errors.len();
    for err in errors {
        report_error(err, output_format);
    }
    if count > 0 {
        error!("Couldn't {verb} {count} files!");
    }
    count
}
