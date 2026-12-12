//! Install the LAB service's two systemd user units once: `oer-lab.socket`
//! holds the service's socket and hands it over, and `oer-lab.service`
//! starts the published run, `stand-tool/current/stand serve`
//! ([`crate::run_dir`]). Nothing installed names a revision of the tree: a
//! client of another run or protocol ends a service that holds nothing and
//! publishes its own run, which the socket starts at the next connection
//! ([`crate::service::client`]). So a change of the stand's logic, of its
//! protocol or of the facts the service reads needs no second install.
//!
//! Before the service first starts, the restrictions and balances the
//! file-locked arbiter kept are imported (`oer_tools_lab_arbiter::import`)
//! and a schema 1 stand file is rewritten to schema 2, the schema 1 file kept
//! beside it. What an install of the earlier form left (the clone it built
//! the service from, its build, its binaries and the wrapper on PATH) is
//! removed once the units name the published run.
use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::Result;
use oer_tools_os_process as process;
use oer_tools_repository_checkout::Checkout;

fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is required to install the stand tool".into())
}

/// Where the published runs and the link to the current one live.
pub fn tool_directory() -> Result<PathBuf> {
    oer_tools_os_durable::xdg::path(oer_tools_os_durable::xdg::Base::Data, "stand-tool")
}

/// The systemd user units of the LAB service.
const UNIT: &str = "oer-lab.service";
const SOCKET_UNIT: &str = "oer-lab.socket";

/// What an install of the earlier form left in the tool's directory.
const EARLIER: [&str; 5] = ["src", "stage", "target", "bin", "installed-commit"];

/// The socket unit: it holds the service's socket in the runtime
/// directory, so a client that connects while the service restarts waits.
pub fn socket_unit() -> String {
    "[Unit]\n\
     Description=open-esp-radio LAB service socket\n\
     \n\
     [Socket]\n\
     ListenStream=%t/open-esp-radio/lab.sock\n\
     SocketMode=0600\n\
     DirectoryMode=0700\n\
     \n\
     [Install]\n\
     WantedBy=sockets.target\n"
        .to_owned()
}

/// The service unit: the published run below `tool`, serving, with the
/// tools on `path`. It starts at login too, so every board is parked before
/// anyone asks. A stop or a crash ends every program a driver started; a
/// service that ended for another run (exit 0) stays down until the socket
/// starts the published one.
pub fn unit(tool: &Path, path: &str) -> String {
    format!(
        "[Unit]\n\
         Description=open-esp-radio LAB service: the stand's one owner\n\
         Requires={SOCKET_UNIT}\n\
         After={SOCKET_UNIT}\n\
         \n\
         [Service]\n\
         ExecStart='{}' serve\n\
         Environment=\"PATH={path}\"\n\
         KillMode=control-group\n\
         Restart=on-failure\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        tool.join("current/stand").display(),
    )
}

/// Whether the installed unit text `installed` is of the earlier form,
/// which starts a binary built from a clone: while it runs, this tree
/// cannot ask it to end.
fn earlier_unit(installed: &str) -> bool {
    installed.contains("oer-tools-lab-service' --root")
}

/// Run `systemctl --user` with `arguments`.
fn systemctl(parent: process::Parent, arguments: &[&str]) -> Result<()> {
    process::run(
        parent,
        process::Program::new("systemctl")
            .arg("--user")
            .args(arguments),
    )
}

/// Install the units for this checkout's run, once.
pub fn run(parent: process::Parent, _ctx: &Checkout) -> Result<()> {
    let tool = tool_directory()?;
    let directory = home()?.join(".config/systemd/user");
    let unit_path = directory.join(UNIT);
    if fs::read_to_string(&unit_path).is_ok_and(|text| earlier_unit(&text))
        && systemctl(parent, &["--quiet", "is-active", UNIT]).is_ok()
    {
        return Err(format!(
            "the running LAB service is of the earlier install, which this tree cannot ask \
             to end: once `cargo stand queue` from a checkout of its version shows no lease, \
             stop it with its socket, `systemctl --user stop {SOCKET_UNIT} {UNIT}`, and \
             install again"
        )
        .into());
    }
    if std::env::var_os(oer_tools_lab_model::paths::ARBITER_ENV).is_none() {
        let previous =
            oer_tools_os_durable::xdg::path(oer_tools_os_durable::xdg::Base::Cache, "arbiter")?;
        if let Some(imported) = oer_tools_lab_arbiter::import::previous(
            &previous,
            &oer_tools_lab_arbiter::Arbiter::open(std::sync::Arc::new(oer_tools_os_durable::Host))?,
        )? {
            println!(
                "imported the stand's earlier records: {} balance(s), {} board(s) under \
                 maintenance, {} quarantined, {}",
                imported.balances,
                imported.maintenance,
                imported.quarantined,
                imported.records.join(", ")
            );
        }
    }
    let stand_file = oer_tools_lab_model::paths::stand_file()?;
    if fs::read_to_string(&stand_file)
        .is_ok_and(|text| oer_tools_lab_model::convert::is_schema_1(&text))
    {
        crate::stand_file::convert(&stand_file, &stand_file)?;
    }
    // The first run, so the socket's first start finds one. A run already
    // published may be serving: a later one is published only by a client
    // the running service answered that it ends.
    if !crate::run_dir::published(&oer_tools_os_durable::Host, &tool)? {
        crate::service::publish_own(&tool)?;
    }
    fs::create_dir_all(&directory)?;
    let path = std::env::var("PATH").unwrap_or_default();
    fs::write(directory.join(SOCKET_UNIT), socket_unit())?;
    fs::write(&unit_path, unit(&tool, &path))?;
    systemctl(parent, &["daemon-reload"])?;
    systemctl(parent, &["enable", SOCKET_UNIT, UNIT])?;
    systemctl(parent, &["start", SOCKET_UNIT])?;
    for name in EARLIER {
        let earlier = tool.join(name);
        match fs::symlink_metadata(&earlier) {
            Ok(found) if found.is_dir() => fs::remove_dir_all(&earlier)?,
            Ok(_) => fs::remove_file(&earlier)?,
            Err(_) => {}
        }
    }
    let wrapper = home()?.join(".local/bin/oer-tools-lab-cli");
    if wrapper.exists() {
        fs::remove_file(&wrapper)?;
    }
    println!(
        "the LAB service's units {SOCKET_UNIT} and {UNIT} start {}: installed once; a \
         client of another run or protocol makes the service follow its tree",
        tool.join("current/stand").display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_starts_the_published_run_and_owns_every_descendant() {
        let text = unit(Path::new("/data/stand-tool"), "/usr/bin:/bin");
        assert!(text.contains("ExecStart='/data/stand-tool/current/stand' serve\n"));
        assert!(text.contains("Requires=oer-lab.socket"));
        assert!(text.contains("KillMode=control-group"));
        assert!(text.contains("Restart=on-failure"));
        assert!(text.contains("Environment=\"PATH=/usr/bin:/bin\""));
        assert!(text.contains("WantedBy=default.target"));
        assert!(!earlier_unit(&text));
    }

    #[test]
    fn a_unit_of_the_earlier_install_is_told_apart() {
        assert!(earlier_unit(
            "ExecStart='/tool/bin/oer-tools-lab-service' --root '/tool/src'\n"
        ));
    }

    #[test]
    fn the_socket_unit_holds_the_service_socket_in_the_runtime_directory() {
        let text = socket_unit();
        assert!(text.contains("ListenStream=%t/open-esp-radio/lab.sock"));
        assert!(text.contains("SocketMode=0600"));
        assert!(text.contains("WantedBy=sockets.target"));
    }
}
