use std::path::Path;
use std::str::FromStr;

use markup_fmt::Language;
use serde::Deserialize;

#[derive(Copy, Clone, Debug, Deserialize, Default, PartialEq, Eq)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    #[default]
    Django,
    Jinja,
}

impl Profile {
    /// Infer the profile from a file's extension: `.jinja`, `.jinja2` and `.j2` are Jinja.
    ///
    /// Returns `None` for any other extension, which the default (Django) covers.
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()? {
            "jinja" | "jinja2" | "j2" => Some(Self::Jinja),
            _ => None,
        }
    }

    pub(crate) const fn markup_language(self) -> Language {
        match self {
            Self::Django => Language::Django,
            Self::Jinja => Language::Jinja,
        }
    }
}

impl FromStr for Profile {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.eq_ignore_ascii_case("django") {
            Ok(Self::Django)
        } else if value.eq_ignore_ascii_case("jinja") {
            Ok(Self::Jinja)
        } else {
            Err(format!(
                "Unknown profile `{value}`, expected `django` or `jinja`"
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_str_is_case_insensitive_and_rejects_unknown() {
        assert_eq!("django".parse::<Profile>(), Ok(Profile::Django));
        assert_eq!("Django".parse::<Profile>(), Ok(Profile::Django));
        assert_eq!("JINJA".parse::<Profile>(), Ok(Profile::Jinja));
        assert_eq!(
            "vue".parse::<Profile>().unwrap_err(),
            "Unknown profile `vue`, expected `django` or `jinja`"
        );
    }
}
