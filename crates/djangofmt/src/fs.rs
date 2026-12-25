use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Return the current working directory, cached after the first call.
///
/// On WASM (where `std::env::current_dir` is unsupported) and on the unlikely
/// event of a read failure, falls back to `.`.
pub fn get_cwd() -> &'static Path {
    static CWD: OnceLock<PathBuf> = OnceLock::new();
    CWD.get_or_init(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
        .as_path()
}

/// Convert an absolute path to be relative to the current working directory.
pub fn relativize_path<P: AsRef<Path>>(path: P) -> String {
    let path = path.as_ref();
    let cwd = get_cwd();
    if let Ok(stripped) = path.strip_prefix(cwd) {
        return stripped.display().to_string();
    }
    path.display().to_string()
}

/// Convert a path to absolute against `root`, resolving `.` and `..` lexically without
/// touching the filesystem.
pub fn normalize_path_to<P: AsRef<Path>, R: AsRef<Path>>(path: P, root: R) -> PathBuf {
    let path = path.as_ref();
    let mut normalized = if path.is_absolute() {
        PathBuf::new()
    } else {
        root.as_ref().to_path_buf()
    };
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            component => normalized.push(component),
        }
    }
    normalized
}

/// Convert a path to an absolute path, based on the cwd.
pub fn normalize_path<P: AsRef<Path>>(path: P) -> PathBuf {
    normalize_path_to(path, get_cwd())
}

/// Anchor a glob at the (already glob-escaped) project root.
///
/// Resolves `.` and `..` lexically; absolute patterns are cleaned but kept as-is.
/// Shared by file discovery and per-file-ignores.
#[must_use]
pub fn normalize_glob(escaped_root: &str, pattern: &str) -> String {
    normalize_path_to(pattern, escaped_root)
        .to_string_lossy()
        .into_owned()
}

/// Finds the nearest `file_name` by traversing directories upward from `start_path`.
///
/// On Unix, a file above `start_path` that belongs to another user is skipped with a warning.
pub fn find_nearest_ancestor_file<P: AsRef<Path>>(
    start_path: P,
    file_name: &str,
) -> Option<PathBuf> {
    let start_path = start_path.as_ref();
    start_path.ancestors().find_map(|directory| {
        let candidate = directory.join(file_name);
        if !candidate.is_file() {
            return None;
        }
        #[cfg(unix)]
        if directory != start_path && !has_trusted_owner(&candidate, start_path) {
            tracing::warn!(
                "Ignoring {}: its owner is neither root nor the owner of {}",
                candidate.display(),
                start_path.display()
            );
            return None;
        }
        Some(candidate)
    })
}

/// Whether `file` belongs to root or to the owner of `start_path`.
///
/// Not to the user running the process: in a container that is often root, on a mounted checkout.
#[cfg(unix)]
fn has_trusted_owner(file: &Path, start_path: &Path) -> bool {
    use std::fs::{Metadata, metadata, symlink_metadata};
    use std::os::unix::fs::MetadataExt;

    let owner = |metadata: std::io::Result<Metadata>| metadata.ok().map(|metadata| metadata.uid());
    let start_owner = owner(metadata(start_path));
    // The owner of a symlink chooses the file it leads to, so check both.
    [symlink_metadata(file), metadata(file)]
        .map(owner)
        .iter()
        .all(|file_owner| *file_owner == Some(0) || *file_owner == start_owner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Project;

    #[test]
    fn returns_none_when_absent() {
        let project = Project::new();
        assert_eq!(
            find_nearest_ancestor_file(project.path(), "marker.toml"),
            None
        );
    }

    #[test]
    fn finds_file_in_start_dir() {
        // Directly in the temp dir, which often belongs to root and not to the owner of the file.
        let file = tempfile::NamedTempFile::new().unwrap();
        let file_name = file.path().file_name().unwrap().to_str().unwrap();
        assert_eq!(
            find_nearest_ancestor_file(file.path().parent().unwrap(), file_name),
            Some(file.path().to_path_buf())
        );
    }

    #[test]
    fn finds_file_in_ancestor_dir() {
        let project = Project::new().file("marker.toml", "").dir("child");
        assert_eq!(
            find_nearest_ancestor_file(project.join("child"), "marker.toml"),
            Some(project.join("marker.toml"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn finds_file_of_root_in_ancestor_dir() {
        let project = Project::new().dir("child");
        std::os::unix::fs::symlink("/etc/passwd", project.join("marker.toml")).unwrap();
        assert_eq!(
            find_nearest_ancestor_file(project.join("child"), "marker.toml"),
            Some(project.join("marker.toml"))
        );
    }
}
