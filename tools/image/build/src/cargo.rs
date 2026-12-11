//! The Cargo commands of an image build: an environment that cannot change
//! the image unseen, and dependency fetching.

use std::{env, ffi::OsString, path::Path};

use oer_tools_os_process::{Parent, Program, Stream};

use crate::Result;

/// The build environment's layout seed variable.
pub const LAYOUT_SEED_ENV: &str = "OER_LAYOUT_SEED";

/// A Cargo command for an image: inherited variables that would change the
/// image without appearing in the checkout are removed, and so is any
/// layout seed (a seed reaches a build only as its recorded seed). The thin
/// line of [`command_of`]: it asks the process for its Cargo and its
/// variables.
pub fn command(parent: Parent) -> Program {
    command_of(
        oer_tools_repository_toolchain::cargo_program(parent),
        env::vars_os().map(|(name, _)| name),
    )
}

/// The Cargo command of [`command`] running `cargo` in a process that
/// inherits the variables `inherited`.
fn command_of(cargo: OsString, inherited: impl Iterator<Item = OsString>) -> Program {
    let mut command = Program::new(cargo);
    for variable in inherited_build_overrides(inherited) {
        command.env_remove(variable);
    }
    command.env_remove(LAYOUT_SEED_ENV);
    // Runtime and probe builds explicitly select an interrupt-analysis spec;
    // no build may inherit one from its caller.
    command.env_remove(oer_tools_image_checks::linker::strict::SPEC_ENV);
    command
}

/// Inherited Cargo variables that would change a firmware image without
/// appearing in the checkout: profiles, build and target settings. The build
/// relies on the repository's Cargo configuration instead. `RUSTFLAGS` stays;
/// job count and target directory do not change the image.
fn inherited_build_overrides(names: impl Iterator<Item = OsString>) -> Vec<OsString> {
    names
        .filter(|name| {
            let name = name.to_string_lossy();
            ["CARGO_PROFILE_", "CARGO_BUILD_", "CARGO_TARGET_"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
                && name != "CARGO_BUILD_JOBS"
                && name != "CARGO_TARGET_DIR"
        })
        .collect()
}

/// Downloads what the workspace at `root` needs and the local Cargo cache
/// lacks, against its one `Cargo.lock`. Cargo runs
/// offline in this repository; an offline `cargo fetch` of a complete cache
/// takes a fraction of a second, and only a missing dependency goes online.
pub fn ensure_fetched(parent: Parent, root: &Path) -> Result<()> {
    let manifest = root.join("Cargo.toml");
    let fetch = |online: bool| -> Result<bool> {
        let mut command = command(parent);
        command
            .current_dir(root)
            .args(["fetch", "--locked", "--manifest-path"])
            .arg(&manifest);
        if online {
            command.args(["--config", "net.offline=false"]);
        } else {
            command.stdout(Stream::null()).stderr(Stream::null());
        }
        Ok(
            oer_tools_os_process::owned::Child::spawn(parent, &mut command)?
                .wait()?
                .success(),
        )
    };
    if fetch(false)? || fetch(true)? {
        Ok(())
    } else {
        Err(format!("cannot fetch the dependencies of {}", manifest.display()).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firmware_builds_drop_inherited_cargo_overrides_that_change_the_image() {
        let names = [
            "CARGO_PROFILE_RELEASE_OPT_LEVEL",
            "CARGO_BUILD_RUSTFLAGS",
            "CARGO_TARGET_RISCV32IMAFC_UNKNOWN_NONE_ELF_RUSTFLAGS",
            "CARGO_BUILD_JOBS",
            "CARGO_TARGET_DIR",
            "RUSTFLAGS",
            "PATH",
        ]
        .map(OsString::from);
        assert_eq!(
            inherited_build_overrides(names.into_iter()),
            [
                "CARGO_PROFILE_RELEASE_OPT_LEVEL",
                "CARGO_BUILD_RUSTFLAGS",
                "CARGO_TARGET_RISCV32IMAFC_UNKNOWN_NONE_ELF_RUSTFLAGS",
            ]
            .map(OsString::from)
        );
    }

    #[test]
    fn an_inherited_layout_seed_never_reaches_a_build() {
        let command = command_of(
            "cargo".into(),
            [LAYOUT_SEED_ENV, "CARGO_PROFILE_FIRMWARE_LTO", "PATH"]
                .map(OsString::from)
                .into_iter(),
        );
        assert_eq!(command.get_program(), "cargo");
        let removed = |asked: &str| {
            command
                .get_envs()
                .any(|(name, value)| name == asked && value.is_none())
        };
        assert!(
            removed(LAYOUT_SEED_ENV),
            "the image's Cargo command must remove {LAYOUT_SEED_ENV}"
        );
        assert!(removed(oer_tools_image_checks::linker::strict::SPEC_ENV));
        // An inherited override is removed, and the rest is inherited.
        assert!(removed("CARGO_PROFILE_FIRMWARE_LTO"));
        assert!(!command.get_envs().any(|(name, _)| name == "PATH"));
        // Neither is ever only inherited: a process without them removes
        // them too.
        let bare = command_of("cargo".into(), std::iter::empty());
        assert!(
            bare.get_envs()
                .any(|(name, value)| name == LAYOUT_SEED_ENV && value.is_none())
        );
    }
}
