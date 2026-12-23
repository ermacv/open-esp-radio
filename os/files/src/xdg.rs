//! The user's state directories of this repository's tools, after the XDG
//! base directory specification: every cache, data store, lock directory
//! and configuration the tools keep outside a checkout lies below
//! `open-esp-radio/` of one of them.
//!
//! A variable that is unset, empty or relative counts as unset, as the
//! specification requires: `$XDG_CACHE_HOME`, else `$HOME/.cache`;
//! `$XDG_DATA_HOME`, else `$HOME/.local/share`; `$XDG_CONFIG_HOME`, else
//! `$HOME/.config`. A tool's own override variable (such as
//! `OER_STAND_ARBITER_DIR`) names the directory itself and is read through
//! [`overridable`]. Two values the specification does not cover are refused
//! ([`Unlocated::Relative`]): a relative override and a relative `HOME`.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use crate::Result;

/// The directory below each base that holds this repository's state.
const APPLICATION: &str = "open-esp-radio";

/// An XDG base directory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Base {
    /// Rebuildable files: build caches, fetched artifacts, locks.
    Cache,
    /// Files a user keeps: run stores, installed tools.
    Data,
    /// The user's configuration files.
    Config,
    /// State a program keeps across runs that is neither configuration nor
    /// rebuildable: what it must not lose, such as the stand's restrictions.
    State,
    /// Per-session runtime files: device locks. `$XDG_RUNTIME_DIR`, else
    /// the cache base.
    Runtime,
}

impl Base {
    /// The variable that names the base.
    pub const fn variable(self) -> &'static str {
        match self {
            Self::Cache => "XDG_CACHE_HOME",
            Self::Data => "XDG_DATA_HOME",
            Self::Config => "XDG_CONFIG_HOME",
            Self::State => "XDG_STATE_HOME",
            Self::Runtime => "XDG_RUNTIME_DIR",
        }
    }

    fn below_home(self) -> &'static str {
        match self {
            Self::Cache => ".cache",
            Self::Data => ".local/share",
            Self::Config => ".config",
            Self::State => ".local/state",
            Self::Runtime => ".cache",
        }
    }
}

/// Overrides the host-wide ESP-IDF cache directory.
pub const ESP_IDF_CACHE_ENV: &str = "OER_IDF_CACHE";

/// The variables that place [`esp_idf_cache`], in the order it reads them.
pub const ESP_IDF_CACHE_VARIABLES: [&str; 3] = [ESP_IDF_CACHE_ENV, Base::Cache.variable(), "HOME"];

/// The host-wide cache of ESP-IDF trees and tools (OpenOCD included).
pub fn esp_idf_cache() -> Result<PathBuf> {
    esp_idf_cache_in(|name| std::env::var_os(name))
}

fn esp_idf_cache_in(variable: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf> {
    overridable_in(ESP_IDF_CACHE_ENV, Base::Cache, "esp-idf", variable)
}

/// Why no directory was located.
#[derive(Debug, Eq, PartialEq)]
pub enum Unlocated {
    /// Neither the base's variable nor `HOME` is set to an absolute path.
    NoHome {
        variable: &'static str,
        relative: String,
    },
    /// `variable` names a relative directory, which this tool refuses: a
    /// tool's own override, or `HOME`.
    Relative { variable: String, value: OsString },
}

impl std::fmt::Display for Unlocated {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoHome { variable, relative } => write!(
                formatter,
                "neither {variable} nor HOME is set to locate {APPLICATION}/{relative}"
            ),
            Self::Relative { variable, value } => write!(
                formatter,
                "{variable} is the relative path {}: name the directory by an absolute path",
                Path::new(value).display()
            ),
        }
    }
}

impl std::error::Error for Unlocated {}

/// `<base>/open-esp-radio/<relative>` from the process environment.
pub fn path(base: Base, relative: &str) -> Result<PathBuf> {
    path_in(base, relative, |name| std::env::var_os(name))
}

/// `$override_variable` when it is set and non-empty, else [`path`].
pub fn overridable(override_variable: &str, base: Base, relative: &str) -> Result<PathBuf> {
    overridable_in(override_variable, base, relative, |name| {
        std::env::var_os(name)
    })
}

/// [`path`] with `variable` reading the environment.
pub fn path_in(
    base: Base,
    relative: &str,
    variable: impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf> {
    // The XDG Base Directory Specification 0.8, "Basics": "All paths
    // set in these environment variables must be absolute. If an
    // implementation encounters a relative path in any of these variables
    // it should consider the path invalid and ignore it."
    let base_directory =
        match variable(base.variable()).filter(|value| Path::new(value).is_absolute()) {
            Some(directory) => PathBuf::from(directory),
            None if base == Base::Runtime => return path_in(Base::Cache, relative, variable),
            None => home(base, relative, variable("HOME"))?.join(base.below_home()),
        };
    Ok(base_directory.join(APPLICATION).join(relative))
}

/// `HOME` for `base`'s default: unset or empty, there is none; relative,
/// it is refused, since no rule says what it is relative to.
fn home(base: Base, relative: &str, value: Option<OsString>) -> Result<PathBuf> {
    match value.filter(|value| !value.is_empty()) {
        None => Err(Box::new(Unlocated::NoHome {
            variable: base.variable(),
            relative: relative.to_owned(),
        })),
        Some(value) => absolute("HOME", value),
    }
}

/// `value` of `variable` as a directory: refused when it is relative.
fn absolute(variable: &str, value: OsString) -> Result<PathBuf> {
    if Path::new(&value).is_absolute() {
        Ok(PathBuf::from(value))
    } else {
        Err(Box::new(Unlocated::Relative {
            variable: variable.to_owned(),
            value,
        }))
    }
}

/// [`overridable`] with `variable` reading the environment. A relative
/// override is refused, not ignored: the user named that directory, and
/// the base would put the state where they did not ask for it.
pub fn overridable_in(
    override_variable: &str,
    base: Base,
    relative: &str,
    variable: impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf> {
    match variable(override_variable).filter(|value| !value.is_empty()) {
        Some(directory) => absolute(override_variable, directory),
        None => path_in(base, relative, variable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into())
        }
    }

    #[test]
    fn the_state_base_lies_below_local_state_without_its_variable() {
        let env = environment(&[("HOME", "/home/u")]);
        assert_eq!(
            path_in(Base::State, "arbiter", &env).unwrap(),
            PathBuf::from("/home/u/.local/state/open-esp-radio/arbiter")
        );
    }

    #[test]
    fn a_set_base_variable_wins_over_home() {
        let env = environment(&[("HOME", "/home/u"), ("XDG_CACHE_HOME", "/cache")]);
        assert_eq!(
            path_in(Base::Cache, "arbiter", &env).unwrap(),
            PathBuf::from("/cache/open-esp-radio/arbiter")
        );
    }

    #[test]
    fn an_empty_base_variable_counts_as_unset() {
        let env = environment(&[
            ("HOME", "/home/u"),
            ("XDG_CACHE_HOME", ""),
            ("XDG_DATA_HOME", ""),
            ("XDG_CONFIG_HOME", ""),
        ]);
        assert_eq!(
            path_in(Base::Cache, "build", &env).unwrap(),
            PathBuf::from("/home/u/.cache/open-esp-radio/build")
        );
        assert_eq!(
            path_in(Base::Data, "hil", &env).unwrap(),
            PathBuf::from("/home/u/.local/share/open-esp-radio/hil")
        );
        assert_eq!(
            path_in(Base::Config, "stand.toml", &env).unwrap(),
            PathBuf::from("/home/u/.config/open-esp-radio/stand.toml")
        );
    }

    #[test]
    fn without_home_or_the_variable_there_is_no_directory() {
        assert!(path_in(Base::Data, "hil", environment(&[("HOME", "")])).is_err());
    }

    #[test]
    fn a_relative_base_variable_counts_as_unset() {
        let env = environment(&[
            ("HOME", "/home/u"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_RUNTIME_DIR", "./run"),
        ]);
        assert_eq!(
            path_in(Base::State, "arbiter", &env).unwrap(),
            PathBuf::from("/home/u/.local/state/open-esp-radio/arbiter")
        );
        assert_eq!(
            path_in(Base::Runtime, "lab.sock", &env).unwrap(),
            PathBuf::from("/home/u/.cache/open-esp-radio/lab.sock")
        );
    }

    fn refusal(result: Result<PathBuf>) -> Unlocated {
        *result.unwrap_err().downcast::<Unlocated>().unwrap()
    }

    #[test]
    fn a_relative_home_is_refused_by_name_and_value() {
        let env = environment(&[("HOME", "home/u")]);
        assert_eq!(
            refusal(path_in(Base::Data, "hil", &env)),
            Unlocated::Relative {
                variable: "HOME".into(),
                value: "home/u".into()
            }
        );
        // An absolute base variable does not need HOME.
        let env = environment(&[("HOME", "home/u"), ("XDG_DATA_HOME", "/data")]);
        assert_eq!(
            path_in(Base::Data, "hil", &env).unwrap(),
            PathBuf::from("/data/open-esp-radio/hil")
        );
    }

    #[test]
    fn a_relative_override_is_refused_by_name_and_value() {
        let env = environment(&[("HOME", "/home/u"), ("OER_X", "elsewhere")]);
        assert_eq!(
            refusal(overridable_in("OER_X", Base::Cache, "x", &env)),
            Unlocated::Relative {
                variable: "OER_X".into(),
                value: "elsewhere".into()
            }
        );
    }

    #[test]
    fn without_home_the_refusal_names_the_base_variable() {
        assert_eq!(
            refusal(path_in(Base::Data, "hil", environment(&[("HOME", "")]))),
            Unlocated::NoHome {
                variable: "XDG_DATA_HOME",
                relative: "hil".into()
            }
        );
    }

    #[test]
    fn a_non_empty_override_names_the_directory_itself() {
        let env = environment(&[("HOME", "/home/u"), ("OER_X", "/elsewhere")]);
        assert_eq!(
            overridable_in("OER_X", Base::Cache, "x", &env).unwrap(),
            PathBuf::from("/elsewhere")
        );
        let env = environment(&[("HOME", "/home/u"), ("OER_X", "")]);
        assert_eq!(
            overridable_in("OER_X", Base::Cache, "x", &env).unwrap(),
            PathBuf::from("/home/u/.cache/open-esp-radio/x")
        );
    }

    #[test]
    fn each_variable_named_as_placing_the_esp_idf_cache_moves_it() {
        for name in ESP_IDF_CACHE_VARIABLES {
            let moved = esp_idf_cache_in(environment(&[(name, "/moved")])).unwrap();
            assert!(moved.starts_with("/moved"), "{name}");
        }
    }
}
