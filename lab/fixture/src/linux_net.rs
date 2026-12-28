//! Where the laptop's radio has its launcher and its files: its programs run
//! under the operator, raised by the launcher (`lab/linux-net/README.md`),
//! and keep what they have in the operator's runtime directory.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// The variable that places the directory of its files.
pub const RUNTIME: &str = "XDG_RUNTIME_DIR";

/// That directory below `$XDG_RUNTIME_DIR`.
pub const STATE: &str = "open-esp-radio/linux-net";

/// The launcher below `$HOME`: the copy of `setpriv` the one-time setup
/// gives its capabilities.
pub const LAUNCHER: &str = ".local/libexec/oer-net-caps";

/// The capabilities the launcher holds permitted and raises ambient, in
/// the words of `getcap` and of the kernel's bits (capability(7):
/// `CAP_NET_BIND_SERVICE` 10, `CAP_NET_ADMIN` 12, `CAP_NET_RAW` 13).
pub const CAPABILITIES: u64 = (1 << 10) | (1 << 12) | (1 << 13);

/// The directory of its files.
pub fn state_dir() -> crate::Result<PathBuf> {
    state_dir_in(|name| std::env::var_os(name))
}

/// The launcher of the user whose home `variable` names.
pub fn launcher_in(variable: impl Fn(&str) -> Option<OsString>) -> crate::Result<PathBuf> {
    let home = variable("HOME")
        .filter(|home| Path::new(home).is_absolute())
        .ok_or("HOME is not set to an absolute path")?;
    Ok(Path::new(&home).join(LAUNCHER))
}

/// [`state_dir`] with `variable` reading the environment. The directory
/// is the runtime directory's alone: without `$XDG_RUNTIME_DIR` there is none.
pub fn state_dir_in(variable: impl Fn(&str) -> Option<OsString>) -> crate::Result<PathBuf> {
    let runtime = variable(RUNTIME)
        .filter(|runtime| Path::new(runtime).is_absolute())
        .ok_or(
            "XDG_RUNTIME_DIR is not set to an absolute path: the laptop's radio keeps its \
             files there (loginctl enable-linger keeps it from boot)",
        )?;
    Ok(Path::new(&runtime).join(STATE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment(name: &str) -> Option<OsString> {
        match name {
            "XDG_RUNTIME_DIR" => Some("/run/user/1000".into()),
            "HOME" => Some("/home/operator".into()),
            _ => None,
        }
    }

    #[test]
    fn the_state_lies_in_the_operators_runtime_directory_and_nowhere_else() {
        assert_eq!(
            state_dir_in(environment).unwrap(),
            Path::new("/run/user/1000/open-esp-radio/linux-net")
        );
        for unset in [None, Some(OsString::from("relative/run"))] {
            let error = state_dir_in(|name| match name {
                "XDG_RUNTIME_DIR" => unset.clone(),
                other => environment(other),
            })
            .unwrap_err();
            assert!(error.to_string().contains("XDG_RUNTIME_DIR"), "{error}");
        }
    }

    #[test]
    fn the_launcher_lies_in_the_operators_home() {
        assert_eq!(
            launcher_in(environment).unwrap(),
            Path::new("/home/operator/.local/libexec/oer-net-caps")
        );
        assert!(launcher_in(|_| None).is_err());
    }
}
