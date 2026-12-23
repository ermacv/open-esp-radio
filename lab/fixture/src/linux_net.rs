//! Where the `linux-net` helper and its state are. The helper runs from the
//! checkout under the operator, its network operations raised by the
//! launcher (`lab/linux-net/README.md`), and keeps its state, its
//! daemons' control sockets and pid files in the operator's runtime
//! directory.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// The pinned DHCP client (`crate::udhcpc::build`) in the checkout this
/// crate was built from.
pub const UDHCPC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../target/hil/udhcpc/busybox"
);

/// The variable that places the helper's state directory.
pub const RUNTIME: &str = "XDG_RUNTIME_DIR";

/// The state directory below `$XDG_RUNTIME_DIR`, as the helper names it.
pub const STATE: &str = "open-esp-radio/linux-net";

/// The private supplicant's control directory below [`STATE`].
pub const SUPPLICANT: &str = "wpa-control";

/// The launcher below `$HOME`: the copy of `setpriv` the one-time setup
/// gives the helper's capabilities.
pub const LAUNCHER: &str = ".local/libexec/oer-net-caps";

/// The capabilities the launcher holds permitted and raises ambient, in
/// the words of `getcap` and of the kernel's bits (capability(7):
/// `CAP_NET_BIND_SERVICE` 10, `CAP_NET_ADMIN` 12, `CAP_NET_RAW` 13).
pub const CAPABILITIES: u64 = (1 << 10) | (1 << 12) | (1 << 13);

/// The helper's state directory.
pub fn state_dir() -> crate::Result<PathBuf> {
    state_dir_in(|name| std::env::var_os(name))
}

/// The private supplicant's control directory, which `wpa_cli -p` names.
pub fn supplicant_dir() -> crate::Result<PathBuf> {
    Ok(state_dir()?.join(SUPPLICANT))
}

/// The launcher of the user whose home `variable` names.
pub fn launcher_in(variable: impl Fn(&str) -> Option<OsString>) -> crate::Result<PathBuf> {
    let home = variable("HOME")
        .filter(|home| Path::new(home).is_absolute())
        .ok_or("HOME is not set to an absolute path")?;
    Ok(Path::new(&home).join(LAUNCHER))
}

/// [`state_dir`] with `variable` reading the environment. The directory
/// is the runtime directory's alone: without `$XDG_RUNTIME_DIR` the helper
/// has no place, and neither has this.
pub fn state_dir_in(variable: impl Fn(&str) -> Option<OsString>) -> crate::Result<PathBuf> {
    let runtime = variable(RUNTIME)
        .filter(|runtime| Path::new(runtime).is_absolute())
        .ok_or(
            "XDG_RUNTIME_DIR is not set to an absolute path: the linux-net helper keeps its \
             state there (loginctl enable-linger keeps it from boot)",
        )?;
    Ok(Path::new(&runtime).join(STATE))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = include_str!("../../linux-net/open-radio-net");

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

    #[test]
    fn the_helper_names_the_same_places_and_capabilities() {
        for line in [
            format!("RUN_DIR=\"${{XDG_RUNTIME_DIR:?}}/{STATE}\""),
            format!("WPA_CTRL=\"$RUN_DIR/{SUPPLICANT}\""),
            format!("LAUNCHER=\"${{HOME:?}}/{LAUNCHER}\""),
            format!("AMBIENT=0x{CAPABILITIES:x}"),
            "UDHCPC=\"$ROOT/target/hil/udhcpc/busybox\"".to_owned(),
        ] {
            assert!(SCRIPT.lines().any(|found| found.trim() == line), "{line}");
        }
        let contract = format!("/usr/bin/printf '{}\\n'", crate::network_client::CONTRACT);
        assert!(
            SCRIPT.lines().any(|found| found.trim() == contract),
            "{contract}"
        );
        // The checkout's root is two folders above this package.
        assert!(UDHCPC.ends_with("/lab/fixture/../../target/hil/udhcpc/busybox"));
    }

    #[test]
    fn the_helper_keeps_nothing_outside_the_runtime_directory() {
        for root in ["/run/", "/var/"] {
            assert!(
                !SCRIPT.contains(root),
                "the helper names a path under {root}"
            );
        }
        for line in [
            "DNSMASQ_LEASES=\"$RUN_DIR/dnsmasq.leases\"",
            "--dhcp-leasefile=\"$DNSMASQ_LEASES\" \\",
        ] {
            assert!(SCRIPT.lines().any(|found| found.trim() == line), "{line}");
        }
    }

    #[test]
    fn each_operation_names_the_build_it_needs() {
        for line in [
            "HOSTAPD_BUILD=\"cargo stand fixture build-hostapd\"",
            "UDHCPC_BUILD=\"cargo stand fixture build-udhcpc\"",
            "CLIENT_BUILD=\"CARGO_TARGET_DIR=target cargo build --locked -p oer-lab-fixture-helpers\"",
            "need \"$HOSTAPD\" \"$HOSTAPD_BUILD\"",
            "need \"$CLIENT_TOOL\" \"$CLIENT_BUILD\"",
            "need \"$UDHCPC\" \"$UDHCPC_BUILD\"",
        ] {
            assert!(SCRIPT.lines().any(|found| found.trim() == line), "{line}");
        }
    }
}
