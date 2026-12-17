use std::fs;
use std::io::{self, Write as _};
use std::panic::RefUnwindSafe;
use std::path::{Path, PathBuf};

use djangofmt_formatter::panic::catch_unwind;
use djangofmt_syntax::ParseError;
use markup_fmt::FormatError;
use rayon::iter::Either::{Left, Right};
use rayon::iter::{IntoParallelRefIterator, ParallelIterator};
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

/// The templates a command runs on.
pub(crate) enum CommandInput {
    Files(Vec<PathBuf>),
    /// Standard input, with its normalized `--stdin-filename` when provided.
    Stdin(Option<PathBuf>),
}

impl CommandInput {
    /// Run `f` on each template, converting a panic into a [`CommandError::Panic`] so the run survives it.
    ///
    /// Results and errors come in the resolved files' sorted order, which rayon keeps.
    pub(crate) fn process<'a, T: Send>(
        &'a self,
        f: impl Fn(Source<'a>) -> SourceResult<T> + Sync + RefUnwindSafe,
    ) -> (Vec<T>, Vec<CommandError>) {
        let run = |source: Source<'a>| {
            catch_unwind(|| f(source)).unwrap_or_else(|error| {
                Err(CommandError::Panic(source.owned_path(), Box::new(error)).into())
            })
        };
        match self {
            Self::Files(files) => files
                .par_iter()
                .map(|path| run(Source::File(path)))
                .partition_map(|result| match result {
                    Ok(result) => Left(result),
                    Err(err) => Right(*err),
                }),
            // A single template is not worth starting the thread pool for.
            Self::Stdin(path) => match run(Source::Stdin(path.as_deref())) {
                Ok(result) => (vec![result], Vec::new()),
                Err(err) => (Vec::new(), vec![*err]),
            },
        }
    }
}

/// Shared preamble of `format` and `check`: loads pyproject settings and resolves files or stdin.
pub(crate) struct ResolvedCommand {
    pub pyproject: PyprojectSettings,
    /// [`None`] when `--stdin-filename` is force-excluded: skip it, and parrot stdin when writing.
    pub input: Option<CommandInput>,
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
        match stdin_filename.map(normalize_path) {
            Some(path) if is_force_excluded(&path, &discovery_config)? => None,
            path => Some(CommandInput::Stdin(path)),
        }
    } else {
        Some(CommandInput::Files(resolve_files(
            files,
            &discovery_config,
        )?))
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

    /// Write the `updated` text back, [`None`] meaning nothing changed.
    ///
    /// Stdin is then echoed as is, so editors piping it back never end up with an empty buffer.
    pub(crate) fn write_back(self, original: &str, updated: Option<&str>) -> SourceResult<()> {
        match (self, updated) {
            (Self::File(_), None) => Ok(()),
            (Self::File(path), Some(updated)) => fs::write(path, updated),
            (Self::Stdin(_), _) => io::stdout()
                .lock()
                .write_all(updated.unwrap_or(original).as_bytes()),
        }
        .map_err(|err| CommandError::Write(self.owned_path(), err).into())
    }

    pub(crate) fn parse_error(self, source: String, err: &FormatError) -> Box<CommandError> {
        Box::new(CommandError::Parse(
            self.owned_path(),
            ParseError::new(path_display(self.path()), source, err),
        ))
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
