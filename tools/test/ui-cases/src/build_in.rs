//! A build of a test's own: cargo's target directory and its build
//! directory, both in a directory the test owns.

use std::{path::Path, process::Command};

/// A cargo command whose whole build stays in one directory.
pub trait BuildIn {
    /// Give the command `build` as its target directory and as its build
    /// directory. A configured `build.build-dir` (the user's cargo
    /// configuration, or `CARGO_BUILD_BUILD_DIR`) otherwise takes cargo's
    /// intermediate files out of the test's directory, one new directory a
    /// run that nothing removes; `--config` is above both.
    fn build_in(&mut self, build: &Path) -> &mut Self;

    /// Give the command `build` as its build directory alone: for a
    /// command with no target directory (`cargo metadata`), which still
    /// writes the compiler's description (`.rustc_info.json`) there.
    fn build_dir_in(&mut self, build: &Path) -> &mut Self;
}

impl BuildIn for Command {
    fn build_in(&mut self, build: &Path) -> &mut Self {
        self.arg("--target-dir").arg(build).build_dir_in(build)
    }

    fn build_dir_in(&mut self, build: &Path) -> &mut Self {
        self.arg("--config")
            .arg(format!("build.build-dir={}", toml_string(build)))
    }
}

/// `path` as a TOML basic string: quoted, with `"`, `\` and control
/// characters escaped.
///
/// # Panics
/// When `path` is not UTF-8, which TOML cannot name.
fn toml_string(path: &Path) -> String {
    let text = path.to_str().expect("a build directory TOML can name");
    let mut quoted = String::with_capacity(text.len().saturating_add(2));
    quoted.push('"');
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            control if control.is_control() => {
                quoted.push_str(&format!("\\u{:04X}", u32::from(control)));
            }
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_directory_is_a_toml_basic_string() {
        assert_eq!(toml_string(Path::new("/a b/c")), r#""/a b/c""#);
        assert_eq!(
            toml_string(Path::new("/q\"u\\o\tt")),
            r#""/q\"u\\o\u0009t""#
        );
    }

    #[test]
    fn a_command_without_a_target_directory_is_given_its_build_directory() {
        let mut cargo = Command::new("cargo");
        cargo.arg("metadata").build_dir_in(Path::new("/own/build"));
        let arguments: Vec<_> = cargo.get_args().collect();
        assert_eq!(
            arguments,
            ["metadata", "--config", "build.build-dir=\"/own/build\""]
        );
    }

    #[test]
    fn the_build_is_both_the_target_and_the_build_directory() {
        let mut cargo = Command::new("cargo");
        cargo.arg("build").build_in(Path::new("/own/build"));
        let arguments: Vec<_> = cargo.get_args().collect();
        assert_eq!(
            arguments,
            [
                "build",
                "--target-dir",
                "/own/build",
                "--config",
                "build.build-dir=\"/own/build\""
            ]
        );
    }
}
