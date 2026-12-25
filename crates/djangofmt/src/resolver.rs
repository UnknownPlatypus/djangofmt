use std::fs;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use globset::{Glob, GlobSet, GlobSetBuilder, escape};
use ignore::WalkBuilder;
use rustc_hash::{FxHashMap, FxHashSet};
use tracing::{debug, warn};

use crate::args::FileSelectionArgs;
use crate::config::resolve_bool_arg;
use crate::error::Error;
use crate::pyproject::PyprojectSettings;

/// Default file patterns to include when discovering files.
pub const DEFAULT_INCLUDE: &[&str] = &["*.html", "*.jinja", "*.jinja2", "*.j2"];

/// Default directory/file patterns to exclude when discovering files.
pub const DEFAULT_EXCLUDE: &[&str] = &[
    ".bzr",
    ".direnv",
    ".eggs",
    ".git",
    ".git-rewrite",
    ".hg",
    ".mypy_cache",
    ".nox",
    ".pants.d",
    ".pytype",
    ".ruff_cache",
    ".svn",
    ".tox",
    ".venv",
    "__pypackages__",
    "_build",
    "buck-out",
    "dist",
    "node_modules",
    "venv",
];

/// Resolved File selection configuration after merging CLI, pyproject, and defaults.
#[derive(Debug)]
pub struct ResolvedDiscoveryConfig {
    /// List of file path patterns to exclude.
    pub exclude: Vec<String>,
    /// List of file path patterns to include.
    pub include: Vec<String>,
    /// Respect `.gitignore` files when discovering files.
    pub respect_gitignore: bool,
    /// Enforce exclusions, even for paths passed to djangofmt directly on the command-line.
    pub force_exclude: bool,
    /// Anchor for path-relative `include`/`exclude` patterns (the `pyproject.toml` directory).
    pub project_root: PathBuf,
}

impl ResolvedDiscoveryConfig {
    /// Build a resolved config by merging CLI args, pyproject settings, and defaults.
    ///
    /// Precedence (highest to lowest): CLI > pyproject > defaults.
    #[must_use]
    pub fn new(
        cli: &FileSelectionArgs,
        pyproject: &PyprojectSettings,
        project_root: &Path,
    ) -> Self {
        let mut exclude = cli
            .exclude
            .clone()
            .or_else(|| pyproject.exclude.clone())
            .unwrap_or_else(|| DEFAULT_EXCLUDE.iter().map(|s| (*s).to_string()).collect());
        exclude.extend(
            pyproject
                .extend_exclude
                .iter()
                .chain(cli.extend_exclude.iter())
                .flatten()
                .cloned(),
        );

        let mut include = pyproject
            .include
            .clone()
            .unwrap_or_else(|| DEFAULT_INCLUDE.iter().map(|s| (*s).to_string()).collect());
        include.extend(pyproject.extend_include.iter().flatten().cloned());

        Self {
            exclude,
            include,
            respect_gitignore: resolve_bool_arg(cli.respect_gitignore, cli.no_respect_gitignore)
                .or(pyproject.respect_gitignore)
                .unwrap_or(true),
            force_exclude: resolve_bool_arg(cli.force_exclude, cli.no_force_exclude)
                .or(pyproject.force_exclude)
                .unwrap_or(false),
            project_root: crate::fs::normalize_path(project_root),
        }
    }
}

/// Include or exclude patterns: every pattern anchored at the project root, and
/// separator-free patterns also added bare so they match any basename (or, since `*` crosses `/`, any path for globs like `*.html`).
struct PathMatcher {
    set: GlobSet,
}

impl PathMatcher {
    fn new(patterns: &[String], project_root: &Path, kind: &str) -> Result<Self, Error> {
        let escaped_root = escape(&project_root.to_string_lossy());
        let compile = |glob: &str, pattern: &str| {
            Glob::new(glob)
                .map_err(|e| Error::Resolve(format!("Invalid {kind} pattern '{pattern}': {e}")))
        };
        let mut builder = GlobSetBuilder::new();
        for pattern in patterns {
            builder.add(compile(
                &crate::fs::normalize_glob(&escaped_root, pattern),
                pattern,
            )?);
            if !pattern.contains(std::path::MAIN_SEPARATOR) {
                builder.add(compile(pattern, pattern)?);
            }
        }
        Ok(Self {
            set: builder
                .build()
                .map_err(|e| Error::Resolve(format!("Failed to build {kind} patterns: {e}")))?,
        })
    }

    /// Matches `include`: the full path against the set.
    fn is_match(&self, path: &Path) -> bool {
        self.set.is_match(path)
    }

    /// Matches `exclude`: the full path or its basename.
    fn is_match_or_basename(&self, path: &Path) -> bool {
        self.set.is_match(path) || path.file_name().is_some_and(|name| self.set.is_match(name))
    }

    /// Whether `path` or any ancestor up to `project_root` matches. The walk prunes excluded
    /// directories, but explicitly-passed paths never reach it, so they check parents here.
    fn matches_ancestor(&self, path: &Path, project_root: &Path) -> bool {
        for ancestor in path.ancestors() {
            if self.is_match_or_basename(ancestor) {
                return true;
            }
            if ancestor == project_root {
                break;
            }
        }
        false
    }
}

/// Return `true` if the given filename should be force-excluded based on the resolved configuration.
/// Returns `false` if `force_exclude` is disabled.
pub fn is_force_excluded(filename: &Path, config: &ResolvedDiscoveryConfig) -> Result<bool, Error> {
    if !config.force_exclude {
        return Ok(false);
    }
    let exclude = PathMatcher::new(&config.exclude, &config.project_root, "exclude")?;
    // Stdin filenames may be relative to the cwd and may not exist on disk.
    let path = crate::fs::normalize_path(filename);
    Ok(exclude.matches_ancestor(&path, &config.project_root))
}

/// Resolve a list of CLI paths (files and/or directories) into a flat, sorted list of files
/// to process, with a single path per real file.
pub fn resolve_files(
    paths: &[PathBuf],
    config: &ResolvedDiscoveryConfig,
) -> Result<Vec<PathBuf>, Error> {
    let mut files: Vec<PathBuf> = Vec::with_capacity(paths.len());
    let mut dirs: Vec<PathBuf> = vec![];
    let mut walked: Vec<PathBuf> = vec![];
    let mut links: Vec<PathBuf> = vec![];
    // Whether several paths may lead to one file.
    let mut may_alias = false;
    #[cfg(unix)]
    let mut inodes = FxHashSet::default();

    // Paths are normalized lexically (absolute, `.`/`..` resolved, symlinks untouched)
    // so they line up with the patterns anchored at the project root.
    for path in paths {
        let Ok(metadata) = fs::metadata(path) else {
            return Err(Error::Resolve(format!(
                "Path does not exist: {}",
                path.display()
            )));
        };
        let path = crate::fs::normalize_path(path);
        if metadata.is_file() {
            #[cfg(unix)]
            let aliased = !inodes.insert((metadata.dev(), metadata.ino()));
            // Stable std has no file id here, so a symlinked parent directory goes unnoticed.
            #[cfg(not(unix))]
            let aliased = path.is_symlink();
            may_alias |= aliased;
            files.push(path);
        } else if metadata.is_dir() {
            dirs.push(path);
        }
    }

    let exclude = PathMatcher::new(&config.exclude, &config.project_root, "exclude")?;

    // When force_exclude is enabled, apply exclude patterns to explicitly-passed paths too.
    if config.force_exclude {
        let retain = |paths: &mut Vec<PathBuf>| {
            paths.retain(|path| {
                let excluded = exclude.matches_ancestor(path, &config.project_root);
                if excluded {
                    debug!("Force-excluded: {}", path.display());
                }
                !excluded
            });
        };
        retain(&mut files);
        retain(&mut dirs);
    }

    // Walk all directories with a single parallel WalkBuilder.
    if let Some((first, rest)) = dirs.split_first() {
        let include = PathMatcher::new(&config.include, &config.project_root, "include")?;

        let mut builder = WalkBuilder::new(first);
        for dir in rest {
            builder.add(dir);
        }
        builder.current_dir(crate::fs::get_cwd());
        builder
            .standard_filters(config.respect_gitignore)
            .hidden(false)
            .filter_entry(move |entry| {
                if exclude.is_match_or_basename(entry.path()) {
                    debug!("Excluded: {}", entry.path().display());
                    return false;
                }
                // Directories descend; everything else (symlinks included) is a
                // file candidate and must match the include set.
                entry.file_type().is_none_or(|ft| ft.is_dir()) || include.is_match(entry.path())
            });

        let state = WalkFilesState::new();
        let mut visitor_builder = FileVisitorBuilder::new(&state);
        builder.build_parallel().visit(&mut visitor_builder);
        (walked, links) = state.finish();
        may_alias |= !links.is_empty() || paths.len() > 1;
    }

    if may_alias {
        links.append(&mut files);
        files = drop_aliases(walked, links, &dirs);
    } else {
        files.append(&mut walked);
    }

    // Byte order: `PathBuf::cmp` compares component-wise, a measurable cost before rayon starts.
    // Every path here is normalized, so byte equality is path equality and dedup can share the key.
    files.sort_unstable_by(|a, b| a.as_os_str().cmp(b.as_os_str()));
    files.dedup_by(|a, b| a.as_os_str() == b.as_os_str());

    debug!("Resolved {} files to process", files.len());
    Ok(files)
}

/// Keep one path per real file, as two workers rewriting the same file can lose its content.
///
/// `links` are the paths to resolve one by one: the walked symlinks and the explicit files.
fn drop_aliases(walked: Vec<PathBuf>, links: Vec<PathBuf>, dirs: &[PathBuf]) -> Vec<PathBuf> {
    // The walk follows no directory symlink, so only its roots can hide one.
    let symlinked_roots: FxHashMap<&Path, PathBuf> = dirs
        .iter()
        .filter_map(|dir| Some((dir.as_path(), fs::canonicalize(dir).ok()?)))
        .filter(|(dir, real)| dir != real)
        .collect();
    let walked_real_path = |file: &Path| {
        file.ancestors().find_map(|dir| {
            let real = symlinked_roots.get(dir)?;
            Some(real.join(file.strip_prefix(dir).ok()?))
        })
    };

    let mut files: Vec<PathBuf> = vec![];
    // `(real path, is a link, path)`, to sort the file's own name before the links to it.
    let mut aliases: Vec<(PathBuf, bool, PathBuf)> = vec![];
    for file in walked {
        match walked_real_path(&file) {
            Some(real) => aliases.push((real, false, file)),
            None => files.push(file),
        }
    }
    for link in links {
        match link_target(&link) {
            Some(real) if real == link => files.push(link),
            Some(real) => aliases.push((real, link.is_symlink(), link)),
            None => debug!("Not a link to a regular file: {}", link.display()),
        }
    }

    aliases.sort_unstable();
    aliases.dedup_by(|(a, ..), (b, ..)| a == b);
    let real_files: FxHashSet<&Path> = files.iter().map(PathBuf::as_path).collect();
    aliases.retain(|(real, ..)| !real_files.contains(real.as_path()));
    files.extend(aliases.into_iter().map(|(.., path)| path));
    files
}

/// The real path of `link`, or `None` when it leads to anything but a regular file.
fn link_target(link: &Path) -> Option<PathBuf> {
    if fs::metadata(link).is_ok_and(|metadata| !metadata.is_file()) {
        return None;
    }
    // A broken link stands for itself, so that reading it reports the error.
    Some(fs::canonicalize(link).unwrap_or_else(|_| link.to_path_buf()))
}

/// Shared state across all parallel walk visitors.
struct WalkFilesState {
    files: Mutex<Vec<PathBuf>>,
    links: Mutex<Vec<PathBuf>>,
}

impl WalkFilesState {
    const fn new() -> Self {
        Self {
            files: Mutex::new(vec![]),
            links: Mutex::new(vec![]),
        }
    }

    /// The walked files, and the walked symlinks.
    fn finish(self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        (
            self.files.into_inner().expect("walk visitor panicked"),
            self.links.into_inner().expect("walk visitor panicked"),
        )
    }
}

struct FileVisitorBuilder<'s> {
    state: &'s WalkFilesState,
}

impl<'s> FileVisitorBuilder<'s> {
    const fn new(state: &'s WalkFilesState) -> Self {
        Self { state }
    }
}

impl<'s> ignore::ParallelVisitorBuilder<'s> for FileVisitorBuilder<'s> {
    fn build(&mut self) -> Box<dyn ignore::ParallelVisitor + 's> {
        Box::new(FileVisitor {
            local_files: vec![],
            global: self.state,
        })
    }
}

struct FileVisitor<'s> {
    local_files: Vec<PathBuf>,
    global: &'s WalkFilesState,
}

impl ignore::ParallelVisitor for FileVisitor<'_> {
    fn visit(&mut self, entry: Result<ignore::DirEntry, ignore::Error>) -> ignore::WalkState {
        match entry {
            Ok(entry) if entry.file_type().is_some_and(|ft| ft.is_symlink()) => {
                debug!("Discovered link: {}", entry.path().display());
                let mut links = self.global.links.lock().expect("walk visitor panicked");
                links.push(entry.into_path());
            }
            // `filter_entry` already matched non-directories against the include set.
            Ok(entry) if entry.file_type().is_some_and(|ft| !ft.is_dir()) => {
                debug!("Discovered: {}", entry.path().display());
                self.local_files.push(entry.into_path());
            }
            Ok(_) => {}
            Err(err) => {
                warn!("Error walking directory: {err}");
            }
        }
        ignore::WalkState::Continue
    }
}

impl Drop for FileVisitor<'_> {
    fn drop(&mut self) {
        let files = &mut *self.global.files.lock().expect("walk visitor panicked");

        if files.is_empty() {
            *files = std::mem::take(&mut self.local_files);
        } else {
            files.append(&mut self.local_files);
        }
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use tempfile::tempdir;

    use super::*;
    use crate::test_support::Project;

    fn default_cli() -> FileSelectionArgs {
        FileSelectionArgs::default()
    }

    fn default_pyproject() -> PyprojectSettings {
        PyprojectSettings::default()
    }

    /// Config for the merge-precedence tests, which never discover files so we pass a dummy anchor.
    fn resolved(cli: &FileSelectionArgs, pyproject: &PyprojectSettings) -> ResolvedDiscoveryConfig {
        ResolvedDiscoveryConfig::new(cli, pyproject, Path::new("."))
    }

    /// Helper to create a file in a temp dir.
    fn create_file(base: &Path, relative: &str) {
        let path = base.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, "<div>test</div>").unwrap();
    }

    fn file_names(files: &[PathBuf]) -> Vec<String> {
        files
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect()
    }

    #[test]
    fn defaults() {
        let config = resolved(&default_cli(), &default_pyproject());
        assert_eq!(
            config.include,
            vec!["*.html", "*.jinja", "*.jinja2", "*.j2"]
        );
        assert!(config.exclude.contains(&".git".to_string()));
        assert!(config.exclude.contains(&".venv".to_string()));
        assert!(config.exclude.contains(&"node_modules".to_string()));
        assert!(config.respect_gitignore);
    }

    #[test]
    fn pyproject_exclude_replaces_defaults() {
        let pyproject = PyprojectSettings {
            exclude: Some(vec!["custom_dir".to_string()]),
            ..Default::default()
        };
        let config = resolved(&default_cli(), &pyproject);
        assert_eq!(config.exclude, vec!["custom_dir"]);
    }

    #[test]
    fn pyproject_extend_exclude_adds_to_defaults() {
        let pyproject = PyprojectSettings {
            extend_exclude: Some(vec!["vendor".to_string()]),
            ..Default::default()
        };
        let config = resolved(&default_cli(), &pyproject);
        assert!(config.exclude.contains(&".git".to_string()));
        assert!(config.exclude.contains(&"vendor".to_string()));
    }

    #[test]
    fn cli_exclude_replaces_pyproject_and_defaults() {
        let cli = FileSelectionArgs {
            exclude: Some(vec!["migrations".to_string()]),
            ..Default::default()
        };
        let pyproject = PyprojectSettings {
            exclude: Some(vec!["should_be_replaced".to_string()]),
            ..Default::default()
        };
        let config = resolved(&cli, &pyproject);
        assert_eq!(config.exclude, vec!["migrations"]);
    }

    #[test]
    fn extend_exclude_accumulates_from_both() {
        let cli = FileSelectionArgs {
            extend_exclude: Some(vec!["cli_extra".to_string()]),
            ..Default::default()
        };
        let pyproject = PyprojectSettings {
            extend_exclude: Some(vec!["pyproject_extra".to_string()]),
            ..Default::default()
        };
        let config = resolved(&cli, &pyproject);
        assert!(config.exclude.contains(&"pyproject_extra".to_string()));
        assert!(config.exclude.contains(&"cli_extra".to_string()));
    }

    #[test]
    fn cli_exclude_with_extend_exclude() {
        let cli = FileSelectionArgs {
            exclude: Some(vec!["migrations".to_string()]),
            extend_exclude: Some(vec!["vendor".to_string()]),
            ..Default::default()
        };
        let pyproject = PyprojectSettings {
            extend_exclude: Some(vec!["build".to_string()]),
            ..Default::default()
        };
        let config = resolved(&cli, &pyproject);
        assert!(config.exclude.contains(&"migrations".to_string()));
        assert!(config.exclude.contains(&"build".to_string()));
        assert!(config.exclude.contains(&"vendor".to_string()));
        assert!(!config.exclude.contains(&".git".to_string()));
    }

    #[test]
    fn pyproject_include_replaces_defaults() {
        let pyproject = PyprojectSettings {
            include: Some(vec!["*.txt".to_string()]),
            ..Default::default()
        };
        let config = resolved(&default_cli(), &pyproject);
        assert_eq!(config.include, vec!["*.txt"]);
    }

    #[test]
    fn pyproject_extend_include_adds_to_defaults() {
        let pyproject = PyprojectSettings {
            extend_include: Some(vec!["*.djhtml".to_string()]),
            ..Default::default()
        };
        let config = resolved(&default_cli(), &pyproject);
        assert_eq!(
            config.include,
            vec!["*.html", "*.jinja", "*.jinja2", "*.j2", "*.djhtml"]
        );
    }

    #[test]
    fn respect_gitignore_pyproject_false() {
        let pyproject = PyprojectSettings {
            respect_gitignore: Some(false),
            ..Default::default()
        };
        let config = resolved(&default_cli(), &pyproject);
        assert!(!config.respect_gitignore);
    }

    #[test]
    fn respect_gitignore_cli_overrides_pyproject() {
        let cli = FileSelectionArgs {
            no_respect_gitignore: true,
            ..Default::default()
        };
        let pyproject = PyprojectSettings {
            respect_gitignore: Some(true),
            ..Default::default()
        };
        let config = resolved(&cli, &pyproject);
        assert!(!config.respect_gitignore);
    }

    #[test]
    fn resolve_files_discovers_html_in_directory() {
        let dir = tempdir().unwrap();
        create_file(dir.path(), "a.html");
        create_file(dir.path(), "b.jinja");
        create_file(dir.path(), "c.jinja2");
        create_file(dir.path(), "d.py");
        create_file(dir.path(), "e.css");

        let config = ResolvedDiscoveryConfig::new(&default_cli(), &default_pyproject(), dir.path());
        let files = resolve_files(&[dir.path().to_path_buf()], &config).unwrap();

        let names = file_names(&files);
        assert!(names.contains(&"a.html".to_string()));
        assert!(names.contains(&"b.jinja".to_string()));
        assert!(names.contains(&"c.jinja2".to_string()));
        assert!(!names.contains(&"d.py".to_string()));
        assert!(!names.contains(&"e.css".to_string()));
    }

    #[test]
    fn resolve_files_respects_gitignore() {
        let dir = tempdir().unwrap();
        std::process::Command::new("git")
            .args(["init"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        fs::write(dir.path().join(".gitignore"), "ignored/\n").unwrap();
        create_file(dir.path(), "included.html");
        create_file(dir.path(), "ignored/excluded.html");

        let config = ResolvedDiscoveryConfig::new(&default_cli(), &default_pyproject(), dir.path());
        let files = resolve_files(&[dir.path().to_path_buf()], &config).unwrap();

        let names = file_names(&files);
        assert!(names.contains(&"included.html".to_string()));
        assert!(!names.contains(&"excluded.html".to_string()));
    }

    #[test]
    fn resolve_files_no_respect_gitignore() {
        let dir = tempdir().unwrap();
        std::process::Command::new("git")
            .args(["init"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        fs::write(dir.path().join(".gitignore"), "ignored/\n").unwrap();
        create_file(dir.path(), "included.html");
        create_file(dir.path(), "ignored/also_included.html");

        let pyproject = PyprojectSettings {
            respect_gitignore: Some(false),
            ..Default::default()
        };
        let config = ResolvedDiscoveryConfig::new(&default_cli(), &pyproject, dir.path());
        let files = resolve_files(&[dir.path().to_path_buf()], &config).unwrap();

        let names = file_names(&files);
        assert!(names.contains(&"included.html".to_string()));
        assert!(names.contains(&"also_included.html".to_string()));
    }

    #[test]
    fn resolve_files_nonexistent_path_errors() {
        let config = resolved(&default_cli(), &default_pyproject());
        let result = resolve_files(&[PathBuf::from("/nonexistent/path")], &config);
        result.unwrap_err();
    }

    /// Worked example of the `include` glob semantics: path patterns anchor at the
    /// project root and `*` crosses `/`, while a bare pattern matches at any depth.
    #[test]
    fn resolve_files_include_glob_semantics() {
        let dir = tempdir().unwrap();
        for path in [
            "root.html",
            "templates/page.html",
            "templates/deep/page.html",
            "templates/rnested.html",
            "other/page.html",
        ] {
            create_file(dir.path(), path);
        }

        let matched = |pattern: &str| {
            let pyproject = PyprojectSettings {
                include: Some(vec![pattern.to_string()]),
                ..Default::default()
            };
            let config = ResolvedDiscoveryConfig::new(&default_cli(), &pyproject, dir.path());
            let mut found: Vec<String> = resolve_files(&[dir.path().to_path_buf()], &config)
                .unwrap()
                .iter()
                .map(|p| {
                    p.strip_prefix(dir.path())
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .collect();
            found.sort();
            found
        };

        // Bare pattern: matches at any depth since `*` crosses `/`.
        assert_eq!(
            matched("*.html"),
            [
                "other/page.html",
                "root.html",
                "templates/deep/page.html",
                "templates/page.html",
                "templates/rnested.html"
            ]
        );
        // Includes match the full path only, so a bare pattern that pins a
        // leading literal is effectively anchored at the root.
        assert_eq!(matched("r*.html"), ["root.html"]);
        // Path pattern: anchored at the root, and `*` crosses `/` so nested files match too.
        assert_eq!(
            matched("templates/*.html"),
            [
                "templates/deep/page.html",
                "templates/page.html",
                "templates/rnested.html"
            ]
        );
        // `**/` still spans directories.
        assert_eq!(matched("**/deep/*.html"), ["templates/deep/page.html"]);
    }

    #[test]
    fn resolve_files_exclude_glob_semantics() {
        let dir = tempdir().unwrap();
        for path in [
            "root.html",
            "sub/page.html",
            "sub/deep/page.html",
            "other/sub/page.html",
            "other/page.html",
        ] {
            create_file(dir.path(), path);
        }

        let kept = |pattern: &str| {
            let pyproject = PyprojectSettings {
                exclude: Some(vec![pattern.to_string()]),
                ..Default::default()
            };
            let config = ResolvedDiscoveryConfig::new(&default_cli(), &pyproject, dir.path());
            let mut found: Vec<String> = resolve_files(&[dir.path().to_path_buf()], &config)
                .unwrap()
                .iter()
                .map(|p| {
                    p.strip_prefix(dir.path())
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .collect();
            found.sort();
            found
        };

        // Bare pattern: matches the name at any depth, directories included.
        assert_eq!(kept("sub"), ["other/page.html", "root.html"]);
        // A trailing slash makes it a path pattern anchored at the root.
        assert_eq!(
            kept("sub/"),
            ["other/page.html", "other/sub/page.html", "root.html"]
        );
        // Path pattern: anchored at the root, and `*` crosses `/` so nested files match too.
        assert_eq!(
            kept("sub/*.html"),
            ["other/page.html", "other/sub/page.html", "root.html"]
        );
        // Absolute patterns are matched as-is.
        assert_eq!(
            kept(&dir.path().join("sub").display().to_string()),
            ["other/page.html", "other/sub/page.html", "root.html"]
        );
    }

    /// The walk and explicitly-passed paths share one matcher, so a pattern must not
    /// select differently depending on how the file was reached: patterns anchor at the
    /// project root even when the walk starts deeper.
    #[test]
    fn resolve_files_exclude_agrees_across_walk_and_explicit_paths() {
        let dir = tempdir().unwrap();
        create_file(dir.path(), "sub/deep/page.html");

        let cli = FileSelectionArgs {
            force_exclude: true,
            exclude: Some(vec!["sub/*.html".to_string()]),
            ..Default::default()
        };
        let config = ResolvedDiscoveryConfig::new(&cli, &default_pyproject(), dir.path());

        assert_eq!(
            resolve_files(&[dir.path().to_path_buf()], &config).unwrap(),
            Vec::<PathBuf>::new()
        );
        assert_eq!(
            resolve_files(&[dir.path().join("sub/deep/page.html")], &config).unwrap(),
            Vec::<PathBuf>::new()
        );
        assert_eq!(
            resolve_files(&[dir.path().join("sub")], &config).unwrap(),
            Vec::<PathBuf>::new()
        );
    }

    /// `!` is not negation: the pattern is a literal glob that matches nothing.
    #[test]
    fn resolve_files_negated_exclude_pattern_is_literal() {
        let dir = tempdir().unwrap();
        create_file(dir.path(), "keep.html");

        let pyproject = PyprojectSettings {
            exclude: Some(vec!["!keep.html".to_string()]),
            ..Default::default()
        };
        let config = ResolvedDiscoveryConfig::new(&default_cli(), &pyproject, dir.path());
        let files = resolve_files(&[dir.path().to_path_buf()], &config).unwrap();

        assert_eq!(file_names(&files), ["keep.html"]);
    }

    #[test]
    fn resolve_files_deduplicates() {
        let dir = tempdir().unwrap();
        create_file(dir.path(), "a.html");

        let config = ResolvedDiscoveryConfig::new(&default_cli(), &default_pyproject(), dir.path());
        let explicit = dir.path().join("a.html");
        let files = resolve_files(&[dir.path().to_path_buf(), explicit], &config).unwrap();
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn resolve_files_sorted_deterministically() {
        let dir = tempdir().unwrap();
        create_file(dir.path(), "c.html");
        create_file(dir.path(), "a.html");
        create_file(dir.path(), "b.html");

        let config = ResolvedDiscoveryConfig::new(&default_cli(), &default_pyproject(), dir.path());
        let files = resolve_files(&[dir.path().to_path_buf()], &config).unwrap();

        let names = file_names(&files);
        assert_eq!(names, vec!["a.html", "b.html", "c.html"]);
    }

    #[test]
    fn resolve_files_invalid_glob_pattern_errors() {
        let dir = tempdir().unwrap();
        create_file(dir.path(), "a.html");

        let pyproject = PyprojectSettings {
            include: Some(vec!["[invalid".to_string()]),
            ..Default::default()
        };
        let config = ResolvedDiscoveryConfig::new(&default_cli(), &pyproject, dir.path());
        let result = resolve_files(&[dir.path().to_path_buf()], &config);
        result.unwrap_err();
    }

    #[test]
    fn resolve_files_nested_gitignore() {
        let dir = tempdir().unwrap();
        std::process::Command::new("git")
            .args(["init"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        fs::write(dir.path().join(".gitignore"), "").unwrap();
        fs::create_dir_all(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("sub/.gitignore"), "ignored_nested/\n").unwrap();
        create_file(dir.path(), "sub/included.html");
        create_file(dir.path(), "sub/ignored_nested/excluded.html");

        let config = ResolvedDiscoveryConfig::new(&default_cli(), &default_pyproject(), dir.path());
        let files = resolve_files(&[dir.path().to_path_buf()], &config).unwrap();

        let names = file_names(&files);
        assert!(names.contains(&"included.html".to_string()));
        assert!(!names.contains(&"excluded.html".to_string()));
    }

    #[test]
    fn resolve_files_force_exclude_filters_explicit_files() {
        let dir = tempdir().unwrap();
        create_file(dir.path(), "a.html");
        create_file(dir.path(), "b.html");

        let cli = FileSelectionArgs {
            force_exclude: true,
            exclude: Some(vec!["b.html".to_string()]),
            ..Default::default()
        };
        let config = ResolvedDiscoveryConfig::new(&cli, &default_pyproject(), dir.path());
        let files = resolve_files(
            &[dir.path().join("a.html"), dir.path().join("b.html")],
            &config,
        )
        .unwrap();

        let names = file_names(&files);
        assert!(names.contains(&"a.html".to_string()));
        assert!(!names.contains(&"b.html".to_string()));
    }

    #[test]
    fn resolve_files_force_exclude_outside_project_root() {
        // Outside the root, root-anchored patterns can't apply but name ones still do.
        let root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        create_file(outside.path(), ".venv/a.html");
        create_file(outside.path(), "b.html");

        let cli = FileSelectionArgs {
            force_exclude: true,
            ..Default::default()
        };
        let config = ResolvedDiscoveryConfig::new(&cli, &default_pyproject(), root.path());
        let files = resolve_files(
            &[
                outside.path().join(".venv/a.html"),
                outside.path().join("b.html"),
            ],
            &config,
        )
        .unwrap();

        assert_eq!(file_names(&files), vec!["b.html"]);
    }

    #[test]
    fn resolve_files_force_exclude_filters_explicit_directories() {
        let dir = tempdir().unwrap();
        create_file(dir.path(), ".venv/lib/a.html");

        let cli = FileSelectionArgs {
            force_exclude: true,
            ..Default::default()
        };
        let config = ResolvedDiscoveryConfig::new(&cli, &default_pyproject(), dir.path());
        let files = resolve_files(&[dir.path().join(".venv/lib")], &config).unwrap();

        assert_eq!(files, Vec::<PathBuf>::new());
    }

    #[test]
    fn resolve_files_no_force_exclude_keeps_explicit_files() {
        let dir = tempdir().unwrap();
        create_file(dir.path(), "a.html");
        create_file(dir.path(), "b.html");

        let cli = FileSelectionArgs {
            exclude: Some(vec!["b.html".to_string()]),
            ..Default::default()
        };
        let config = ResolvedDiscoveryConfig::new(&cli, &default_pyproject(), dir.path());
        let files = resolve_files(
            &[dir.path().join("a.html"), dir.path().join("b.html")],
            &config,
        )
        .unwrap();

        assert_eq!(files.len(), 2);
    }

    /// Symlinked directories are not followed, while symlinked files are
    /// discovered under their own (lexical) path, once per real file.
    #[cfg(unix)]
    #[rstest]
    #[case::link_out_of_the_walk(
        &[("z.html", "outside/a.html")],
        &["tree"],
        &["tree/b.html", "tree/z.html"],
    )]
    #[case::several_links_to_one_file(
        &[("y.html", "outside/a.html"), ("z.html", "outside/a.html")],
        &["tree"],
        &["tree/b.html", "tree/y.html"],
    )]
    #[case::link_to_a_walked_file(&[("a.html", "tree/b.html")], &["tree"], &["tree/b.html"])]
    #[case::links_to_a_directory_and_a_device(
        &[("dir", "outside"), ("dir.html", "outside"), ("zero.html", "/dev/zero")],
        &["tree"],
        &["tree/b.html"],
    )]
    #[case::broken_link(&[("a.html", "missing")], &["tree"], &["tree/a.html", "tree/b.html"])]
    #[case::root_behind_a_link(&[("a.html", "tree/b.html")], &["tree_link"], &["tree_link/b.html"])]
    #[case::one_root_by_two_paths(&[], &["tree", "tree_link"], &["tree/b.html"])]
    #[case::explicit_link_and_its_target(
        &[("a.html", "tree/b.html")],
        &["tree_link/a.html", "tree_link/b.html"],
        &["tree_link/b.html"],
    )]
    #[case::explicit_file_behind_a_linked_directory(
        &[],
        &["tree_link/b.html", "tree/b.html"],
        &["tree/b.html"],
    )]
    #[case::explicit_file_behind_a_linked_directory_and_a_walk(
        &[],
        &["tree", "tree_link/b.html"],
        &["tree/b.html"],
    )]
    fn resolve_files_symlinks(
        #[case] links: &[(&str, &str)],
        #[case] args: &[&str],
        #[case] expected: &[&str],
    ) {
        use std::os::unix::fs::symlink;

        let project = Project::new()
            .file("outside/a.html", "")
            .file("tree/b.html", "");
        symlink("tree", project.join("tree_link")).unwrap();
        for (link, target) in links {
            symlink(project.join(target), project.join("tree").join(link)).unwrap();
        }

        let config =
            ResolvedDiscoveryConfig::new(&default_cli(), &default_pyproject(), project.path());
        let args: Vec<PathBuf> = args.iter().map(|arg| project.join(arg)).collect();
        let expected: Vec<PathBuf> = expected.iter().map(|path| project.join(path)).collect();
        assert_eq!(resolve_files(&args, &config).unwrap(), expected);
    }
}
