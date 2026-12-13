use editorconfig_parser::{
    EditorConfig, EditorConfigProperties, EditorConfigProperty, MaxLineLength,
};
use std::{fs, path::Path};
use tracing::{debug, warn};

use djangofmt_formatter::line_width::{IndentWidth, LineLength};

/// Indent/line settings resolved from an `.editorconfig` for a specific file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct EditorconfigSettings {
    pub line_length: Option<LineLength>,
    pub indent_width: Option<IndentWidth>,
}

/// Parse the nearest `.editorconfig` searching upward from the current working directory.
#[must_use]
pub fn load_editorconfig_from_cwd() -> Option<EditorConfig> {
    load_editorconfig(crate::fs::get_cwd())
}

/// Parse the nearest `.editorconfig` searching upward from `start_path`.
///
/// Section globs are anchored at the file's own directory, so the parsed config
/// is resolved against each formatted file's real path via [`resolve_editorconfig`].
pub fn load_editorconfig<P: AsRef<Path>>(start_path: P) -> Option<EditorConfig> {
    let Some(path) = crate::fs::find_nearest_ancestor_file(start_path.as_ref(), ".editorconfig")
    else {
        debug!(
            "No .editorconfig found starting search from: {}",
            start_path.as_ref().display()
        );
        return None;
    };
    let content = match fs::read_to_string(&path) {
        Ok(content) => content,
        Err(err) => {
            warn!("Failed to read {}: {}", path.display(), err);
            return None;
        }
    };
    debug!("Loading options from .editorconfig at: {}", path.display());
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    Some(EditorConfig::parse(&content).with_cwd(dir))
}

/// Resolve `.editorconfig` indent/line settings for `path`.
#[must_use]
pub fn resolve_editorconfig(
    editorconfig: Option<&EditorConfig>,
    path: &Path,
) -> EditorconfigSettings {
    editorconfig.map_or_else(EditorconfigSettings::default, |editorconfig| {
        settings_from(&editorconfig.resolve(path))
    })
}

/// The settings every file shares, or `None` when sections can vary per file.
#[must_use]
pub fn shared_settings(editorconfig: Option<&EditorConfig>) -> Option<EditorconfigSettings> {
    match editorconfig.map(EditorConfig::sections) {
        None | Some([]) => Some(EditorconfigSettings::default()),
        Some([section]) if section.name == "*" => Some(settings_from(&section.properties)),
        Some(_) => None,
    }
}

fn settings_from(properties: &EditorConfigProperties) -> EditorconfigSettings {
    let mut settings = EditorconfigSettings::default();
    if let EditorConfigProperty::Value(size) = properties.indent_size {
        match IndentWidth::try_from(size) {
            Ok(width) => settings.indent_width = Some(width),
            Err(err) => warn!("Ignoring editorconfig indent_size: {err}"),
        }
    }
    if let EditorConfigProperty::Value(MaxLineLength::Number(length)) = properties.max_line_length {
        match LineLength::try_from(length) {
            Ok(line_length) => settings.line_length = Some(line_length),
            Err(err) => warn!("Ignoring editorconfig max_line_length: {err}"),
        }
    }
    settings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Project;
    use rstest::rstest;

    fn settings(editorconfig: &str, file: &str) -> EditorconfigSettings {
        let project = Project::new().file(".editorconfig", editorconfig);
        resolve_editorconfig(
            load_editorconfig(project.path()).as_ref(),
            &project.join(file),
        )
    }

    #[test]
    fn returns_default_when_no_editorconfig() {
        let project = Project::new();
        assert_eq!(
            resolve_editorconfig(
                load_editorconfig(project.path()).as_ref(),
                &project.join("x.html")
            ),
            EditorconfigSettings::default()
        );
    }

    #[test]
    fn ignores_unreadable_editorconfig() {
        let project = Project::new();
        fs::write(project.join(".editorconfig"), b"\xff").unwrap();
        assert!(load_editorconfig(project.path()).is_none());
    }

    #[test]
    fn reads_indent_and_line_length() {
        assert_eq!(
            settings(
                "
root = true

[*]
indent_size = 2
max_line_length = 100
",
                "x.html"
            ),
            EditorconfigSettings {
                line_length: Some(LineLength::try_from(100u16).unwrap()),
                indent_width: Some(IndentWidth::try_from(2u8).unwrap()),
            }
        );
    }

    #[rstest]
    #[case("x.html", 2)]
    #[case("x.jinja", 3)]
    #[case("x.jinja2", 3)]
    #[case("x.j2", 3)]
    fn section_matches_by_file_extension(#[case] file: &str, #[case] expected_indent: u8) {
        let editorconfig = "
[*.html]
indent_size = 2

[*.{jinja,jinja2,j2}]
indent_size = 3
";
        assert_eq!(
            settings(editorconfig, file),
            EditorconfigSettings {
                line_length: None,
                indent_width: Some(IndentWidth::try_from(expected_indent).unwrap()),
            }
        );
    }

    #[test]
    fn shares_settings_only_without_per_file_sections() {
        let none = Project::new();
        assert_eq!(
            shared_settings(load_editorconfig(none.path()).as_ref()),
            Some(EditorconfigSettings::default())
        );

        let root_only = Project::new().file(".editorconfig", "[*]\nindent_size = 2");
        assert_eq!(
            shared_settings(load_editorconfig(root_only.path()).as_ref()),
            Some(EditorconfigSettings {
                line_length: None,
                indent_width: Some(IndentWidth::try_from(2u8).unwrap()),
            })
        );

        let per_extension = Project::new().file(".editorconfig", "[*.html]\nindent_size = 2");
        assert_eq!(
            shared_settings(load_editorconfig(per_extension.path()).as_ref()),
            None
        );
    }

    #[test]
    fn nearest_editorconfig_wins() {
        let project = Project::new()
            .file(".editorconfig", "[*]\nindent_size = 2")
            .file("child/.editorconfig", "[*]\nindent_size = 8");
        // Only the nearest file is used, the parent one is not merged in.
        let editorconfig = load_editorconfig(project.join("child"));
        assert_eq!(
            resolve_editorconfig(editorconfig.as_ref(), &project.join("child/x.html")),
            EditorconfigSettings {
                line_length: None,
                indent_width: Some(IndentWidth::try_from(8u8).unwrap()),
            }
        );
    }

    #[rstest]
    #[case("[*]\nindent_size = 0")]
    #[case("[*]\nindent_size = 17")]
    #[case("[*]\nindent_size = 99999")]
    #[case("[*]\nindent_size = tab")]
    #[case("[*]\nindent_size = unset")]
    #[case("[*]\nmax_line_length = 0")]
    #[case("[*]\nmax_line_length = 321")]
    #[case("[*]\nmax_line_length = 99999")]
    #[case("[*]\nmax_line_length = off")]
    fn ignores_invalid_values(#[case] editorconfig: &str) {
        assert_eq!(
            settings(editorconfig, "x.html"),
            EditorconfigSettings::default()
        );
    }
}
