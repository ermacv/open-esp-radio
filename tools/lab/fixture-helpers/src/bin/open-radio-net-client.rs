//! Finite client profile, DHCP hook and bounded DHCP/ping session of the
//! `linux-net` helper, run by it under the operator with its ambient
//! capabilities; its state is the helper's, in the operator's runtime
//! directory (`oer_tools_lab_fixture::linux_net`).
#![expect(
    clippy::print_stdout,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

use oer_tools_lab_fixture::network_client::{
    Hook, Ipv4, Lease, Ping, Profile, SessionCommand, SessionState,
};
use oer_tools_os_process::{
    self as process, Parent, Program, Stream,
    deadline::{Bound, Deadline},
    ending::Ending,
    grace,
    owned::Child,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::mpsc,
    time::{Duration, Instant},
};

type Result<T> = oer_tools_lab_fixture::Result<T>;

/// The helper's state directory, which the helper made before it started
/// this tool.
fn state() -> Result<PathBuf> {
    oer_tools_lab_fixture::linux_net::state_dir()
}
fn lease_path() -> Result<PathBuf> {
    Ok(state()?.join("client-lease.json"))
}
fn session_path() -> Result<PathBuf> {
    Ok(state()?.join("client-session.json"))
}

fn main() -> process::stub::Role<ExitCode> {
    process::route(helper)
}

fn helper(parent: Parent) -> ExitCode {
    match run(parent) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("linux-net client operation failed: {error}");
            ExitCode::FAILURE
        }
    }
}
fn run(parent: Parent) -> Result<()> {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    let [operation] = arguments.as_slice() else {
        return Err("station helper takes one finite operation".into());
    };
    if operation == "capabilities" {
        println!("{}", oer_tools_lab_fixture::network_client::CONTRACT);
        return Ok(());
    }
    match operation.as_str() {
        "profile" => profile(),
        "dhcp" => session(parent),
        "stop-dhcp" => stop(parent),
        "bound" | "renew" | "deconfig" | "leasefail" | "nak" => hook(parent, operation),
        _ => Err("unknown station helper operation".into()),
    }
}
fn now() -> Result<u64> {
    // DHCP hooks and the session share one suspend-aware monotonic epoch.
    Ok(u64::try_from(
        rustix::time::clock_gettime(rustix::time::ClockId::Boottime).tv_sec,
    )?)
}
/// Write `bytes` to `path` plainly, a file of the operator alone (mode
/// 0600). A reader that reads it while it is written may see a part, which
/// does not parse and fails that read.
fn write_private(path: impl AsRef<Path>, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    Ok(())
}
fn remove(path: impl AsRef<Path>) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
fn ip(parent: Parent, arguments: &[&str]) -> Result<()> {
    let output = process::output(
        parent,
        Program::new("/usr/bin/ip").args(arguments),
        Duration::from_secs(5),
    )?;
    if !output.status.success() {
        return Err("station address operation failed".into());
    }
    Ok(())
}
fn deconfig(parent: Parent) -> Result<()> {
    remove(lease_path()?)?;
    ip(parent, &["-4", "address", "flush", "dev", "wlan0"])
}
fn profile() -> Result<()> {
    let mut input = String::new();
    std::io::stdin().take(2049).read_to_string(&mut input)?;
    let p = Profile::parse(&input)?;
    write_private(
        state()?.join("client-pending.conf"),
        p.supplicant(&oer_tools_lab_fixture::linux_net::supplicant_dir()?)?
            .as_bytes(),
    )?;
    write_private(
        state()?.join("client-pending.json"),
        &serde_json::to_vec(&p.ipv4)?,
    )?;
    print!("{}", p.setup());
    Ok(())
}
fn hook(parent: Parent, event: &str) -> Result<()> {
    let value = |name: &str| std::env::var(name).map_err(|_| "missing DHCP option");
    let event = Hook::parse(event, &value("interface")?)?;
    match event {
        Hook::Deconfig | Hook::LeaseFail | Hook::Nak => deconfig(parent),
        Hook::Bound | Hook::Renew => {
            // All untrusted DHCP fields are validated before any address change.
            let parsed = (|| -> Result<Lease> { Ok(Lease::from_hook_options(now()?, value)?) })();
            let lease = match parsed {
                Ok(l) => l,
                Err(e) => {
                    deconfig(parent)?;
                    return Err(e);
                }
            };
            let previous = previous_lease(fs::read(lease_path()?))?;
            if previous.is_none_or(|old| (old.address, old.prefix) != (lease.address, lease.prefix))
            {
                deconfig(parent)?;
            }
            let cidr = format!("{}/{}", lease.address, lease.prefix);
            ip(parent, &["-4", "address", "replace", &cidr, "dev", "wlan0"])?;
            write_private(lease_path()?, &serde_json::to_vec(&lease)?)?;
            Ok(())
        }
    }
}
/// The lease a bound or renew hook replaces: none when there is no file,
/// and none when it does not parse (a hook killed while it wrote it), so
/// that this hook deconfigures and writes it again.
fn previous_lease(read: std::io::Result<Vec<u8>>) -> Result<Option<Lease>> {
    match read {
        Ok(bytes) => Ok(serde_json::from_slice::<Lease>(&bytes).ok()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn lease() -> Result<Lease> {
    let bytes = fs::read(lease_path()?)?;
    if bytes.len() > 1024 {
        return Err("oversized station lease".into());
    }
    let lease: Lease = serde_json::from_slice(&bytes)?;
    if !lease.active(now()?) {
        return Err("station DHCP lease expired".into());
    }
    Ok(lease)
}
fn emit(value: impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string(&value)?);
    std::io::stdout().flush()?;
    Ok(())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    pid: u32,
    start_ticks: u64,
}

/// A DHCP session; udhcpc and the programs of its close start under
/// `parent`.
struct Session {
    parent: Parent,
    child: Child,
    closed: bool,
}
impl Session {
    /// Start the session; [`session`] holds its lock from before the start
    /// until after the close.
    fn start(parent: Parent) -> Result<Self> {
        let config: Ipv4 =
            serde_json::from_slice(&fs::read(state()?.join("client-network.json"))?)?;
        if !matches!(config, Ipv4::Dhcp {}) {
            return Err("station profile does not request DHCP".into());
        }
        deconfig(parent)?;
        let exe = std::env::current_exe()?;
        let mut cmd = Program::new(oer_tools_lab_fixture::linux_net::UDHCPC);
        cmd.args([
            "-f", "-R", "-n", "-t", "5", "-T", "3", "-A", "1", "-i", "wlan0", "-s",
        ])
        .arg(&exe)
        .stdin(Stream::null())
        .stdout(Stream::null())
        .stderr(Stream::null());
        // BusyBox releases its lease on SIGTERM with -R.
        let child = Child::spawn_with_grace(parent, &mut cmd, grace::RELEASES_ON_SIGTERM)?;
        Ok(Self {
            parent,
            child,
            closed: false,
        })
    }
    /// End udhcpc, then flush the address, remove the marker and
    /// disconnect, whatever came before; fail with the first failure.
    fn close(&mut self) -> Result<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let child = self.child.stop();
        let address = deconfig(self.parent);
        let marker = session_path().and_then(remove);
        let disconnect = disconnect(self.parent);
        released(child?)?;
        address?;
        marker?;
        disconnect?;
        Ok(())
    }
}

/// The close's verdict on udhcpc's end: one killed after its grace may not
/// have sent its DHCP release, and the close fails naming it.
fn released(ending: Ending) -> Result<()> {
    match ending {
        Ending::Killed { grace, .. } => Err(format!(
            "udhcpc did not end within its grace of {} s and was killed: its DHCP release \
             is not known to have been sent",
            grace.duration().as_secs()
        )
        .into()),
        Ending::Unseen {
            grace, unlisted, ..
        } => Err(format!(
            "udhcpc's group could not be listed ({}) and was killed at the end of its grace \
             of {} s: its DHCP release is not known to have been sent",
            unlisted.error(),
            grace.duration().as_secs()
        )
        .into()),
        Ending::ExitedBefore(_) | Ending::WithinGrace(_) => Ok(()),
    }
}

/// How a session's body left it.
#[derive(Debug, PartialEq, Eq)]
enum Leave {
    /// The caller asked to disconnect, or closed its input.
    Disconnected,
    /// The input reader is gone without a word.
    InputGone,
}

/// A session's body and its close both failed.
#[derive(Debug)]
struct BodyAndClose {
    body: Box<dyn std::error::Error + Send + Sync>,
    close: Box<dyn std::error::Error + Send + Sync>,
}
impl std::fmt::Display for BodyAndClose {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}; and closing the session failed: {}",
            self.body, self.close
        )
    }
}
impl std::error::Error for BodyAndClose {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.body)
    }
}

/// What a session answers from its body's result and its close's: each
/// failure that happened, both where both did.
fn ended<T>(body: Result<T>, close: Result<()>) -> Result<T> {
    match (body, close) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(body), Ok(())) => Err(body),
        (Ok(_), Err(close)) => Err(close),
        (Err(body), Err(close)) => Err(BodyAndClose { body, close }.into()),
    }
}

fn disconnect(parent: Parent) -> Result<()> {
    let result = process::output(
        parent,
        Program::new("/usr/bin/wpa_cli")
            .arg("-p")
            .arg(oer_tools_lab_fixture::linux_net::supplicant_dir()?)
            .args(["-i", "wlan0", "disconnect"]),
        Duration::from_secs(5),
    )?;
    if !result.status.success() || String::from_utf8_lossy(&result.stdout).trim() != "OK" {
        return Err("station deauthentication failed".into());
    }
    Ok(())
}
/// The last resort, reached only by a panic: [`session`] closes on every
/// path it returns by.
impl Drop for Session {
    fn drop(&mut self) {
        if process::cleanup(|| self.close()).is_err() {
            eprintln!("linux-net DHCP cleanup failed");
        }
    }
}

/// A session's life is this call: its body, then its close on every path,
/// in the cleanup scope so that a cancellation does not refuse it.
fn session(parent: Parent) -> Result<()> {
    let _signals = process::install_signal_handlers()?;
    // Declared before the session, so that a panic's unwinding closes the
    // session before the lock's destructor gives the lock back.
    let lock = process::lock::FileLock::try_acquire(
        &state()?.join("client-session.lock"),
        process::lock::Mode::Exclusive,
        process::lock::Moved::Variables(&[oer_tools_lab_fixture::linux_net::RUNTIME]),
    )?
    .ok_or("another station DHCP session is running")?;
    let mut session = Session::start(parent)?;
    let body = serve(&mut session);
    let close = process::cleanup(|| session.close());
    if ended(body, close)? == Leave::Disconnected {
        emit(serde_json::json!({"event":"disconnected"}))?;
    }
    if let Some(line) = lock.release_beside().report("the session is closed") {
        eprintln!("{line}");
    }
    Ok(())
}

/// The session's body: the marker, the lease, then the caller's commands.
fn serve(session: &mut Session) -> Result<Leave> {
    let owner = Owner {
        pid: std::process::id(),
        start_ticks: process::proc::start_ticks(std::process::id())
            .ok_or("cannot identify station session")?,
    };
    write_private(session_path()?, &serde_json::to_vec(&owner)?)?;
    let deadline = Deadline::after(Instant::now(), Duration::from_secs(30));
    loop {
        process::check_cancelled()?;
        if session.child.try_wait()?.is_some() {
            return Err("DHCP client exited before acquiring a lease".into());
        }
        if let Ok(current) = lease() {
            emit(serde_json::json!({"event":"bound","lease":current}))?;
            break;
        }
        if deadline.has_passed(Instant::now()) {
            return Err("station DHCP acquisition timed out".into());
        }
        process::sleep(Duration::from_millis(100))?;
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut input = BufReader::new(std::io::stdin());
        loop {
            let mut line = String::new();
            let reply = match input.by_ref().take(65).read_line(&mut line) {
                Ok(0) => Ok(None),
                Ok(_) if line.len() <= 64 => SessionCommand::parse(&line).map(Some),
                _ => Err("invalid station command"),
            };
            let done = !matches!(reply, Ok(Some(_)));
            if sender.send(reply).is_err() || done {
                break;
            }
        }
    });
    let started = Instant::now();
    let elapsed = || u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let mut state = SessionState::new(0)?;
    loop {
        process::check_cancelled()?;
        state.remaining(elapsed())?;
        if session.child.try_wait()?.is_some() {
            return Err("DHCP client stopped during station session".into());
        }
        lease()?;
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(Ok(Some(SessionCommand::Status))) => {
                state.command(SessionCommand::Status, elapsed())?;
                emit(serde_json::json!({"event":"lease","lease":lease()?}))?
            }
            Ok(Ok(Some(SessionCommand::Ping))) => {
                let remaining = state.command(SessionCommand::Ping, elapsed())?;
                let before = lease()?;
                let output = process::output(
                    session.parent,
                    Program::new("/usr/bin/ping")
                        .args(["-n", "-c", "100", "-i", "1", "-W", "1", "-I", "wlan0"])
                        .arg(before.router.to_string()),
                    Duration::from_micros(remaining.min(115_000_000)),
                )?;
                let text = std::str::from_utf8(&output.stdout)
                    .map_err(|_| "invalid station ping output")?;
                let ping =
                    Ping::parse(text, output.status.code().ok_or("station ping terminated")?)?;
                emit(serde_json::json!({"event":"ping","ping":ping}))?;
                let after = lease()?;
                if (before.address, before.router, before.prefix)
                    != (after.address, after.router, after.prefix)
                {
                    return Err("station DHCP identity changed during ping".into());
                }
            }
            Ok(Ok(Some(SessionCommand::Disconnect))) | Ok(Ok(None)) => {
                state.command(SessionCommand::Disconnect, elapsed())?;
                return Ok(Leave::Disconnected);
            }
            Ok(Err(e)) => return Err(e.into()),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(Leave::InputGone),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

fn stop(parent: Parent) -> Result<()> {
    let record = match fs::read(session_path()?) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    if let Some(bytes) = record {
        let owner: Owner = serde_json::from_slice(&bytes)?;
        let pid = i32::try_from(owner.pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .ok_or("invalid station session process identity")?;
        let fd = match rustix::process::pidfd_open(pid, rustix::process::PidfdFlags::empty()) {
            Ok(fd) => Some(fd),
            Err(e) if e == rustix::io::Errno::SRCH => None,
            Err(e) => return Err(e.into()),
        };
        if let Some(fd) = fd
            && process::proc::start_ticks(owner.pid) == Some(owner.start_ticks)
        {
            if !exited(&fd)? {
                if fs::read_link(format!("/proc/{}/exe", owner.pid)).ok()
                    != Some(std::env::current_exe()?)
                {
                    return Err("station session marker names an unknown live program".into());
                }
                match rustix::process::pidfd_send_signal(&fd, rustix::process::Signal::TERM) {
                    Ok(()) => {}
                    Err(e) if e == rustix::io::Errno::SRCH => {}
                    Err(e) => return Err(e.into()),
                }
            }
            let end = Bound::after(Instant::now(), Duration::from_secs(20));
            while !exited(&fd)? {
                if end.has_passed(Instant::now()) {
                    return Err("station session did not clean up".into());
                }
                process::sleep(Duration::from_millis(100))?;
            }
        }
    }
    deconfig(parent)?;
    remove(session_path()?)?;
    Ok(())
}

fn exited(fd: &std::os::fd::OwnedFd) -> Result<bool> {
    let mut fds = [rustix::event::PollFd::new(fd, rustix::event::PollFlags::IN)];
    Ok(rustix::event::poll(
        &mut fds,
        Some(&rustix::event::Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        }),
    )? > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(text: &str) -> Result<()> {
        Err(text.into())
    }

    #[test]
    fn a_session_answers_each_failure_of_its_body_and_its_close() {
        assert_eq!(
            ended(Ok(Leave::Disconnected), Ok(())).unwrap(),
            Leave::Disconnected
        );
        let body = ended(failure("the lease expired"), Ok(())).unwrap_err();
        assert_eq!(body.to_string(), "the lease expired");
        let close = ended(Ok(Leave::InputGone), failure("udhcpc was killed")).unwrap_err();
        assert_eq!(close.to_string(), "udhcpc was killed");
        let both = ended(failure("the lease expired"), failure("udhcpc was killed")).unwrap_err();
        assert_eq!(
            both.to_string(),
            "the lease expired; and closing the session failed: udhcpc was killed"
        );
        let both = both.downcast::<BodyAndClose>().unwrap();
        assert_eq!(both.close.to_string(), "udhcpc was killed");
    }

    #[test]
    fn a_previous_lease_cut_short_is_absent_and_a_failed_read_an_error() {
        let whole = Lease {
            address: std::net::Ipv4Addr::new(192, 0, 2, 10),
            prefix: 24,
            router: std::net::Ipv4Addr::new(192, 0, 2, 1),
            server: std::net::Ipv4Addr::new(192, 0, 2, 1),
            obtained_at: 5,
            expires_at: 65,
        };
        let bytes = serde_json::to_vec(&whole).unwrap();
        let read = previous_lease(Ok(bytes.clone())).unwrap().unwrap();
        assert_eq!((read.address, read.prefix), (whole.address, whole.prefix));
        for cut in [0, 1, bytes.len() - 1] {
            assert!(previous_lease(Ok(bytes[..cut].to_vec())).unwrap().is_none());
        }
        let absent = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert!(previous_lease(Err(absent)).unwrap().is_none());
        let refused = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(previous_lease(Err(refused)).is_err());
    }

    #[test]
    fn a_udhcpc_killed_after_its_grace_fails_the_close_naming_the_release() {
        use std::os::unix::process::ExitStatusExt;
        let status = std::process::ExitStatus::from_raw(0);
        assert!(released(Ending::WithinGrace(status)).is_ok());
        assert!(released(Ending::ExitedBefore(status)).is_ok());
        let killed = released(Ending::Killed {
            status,
            grace: grace::RELEASES_ON_SIGTERM,
        })
        .unwrap_err()
        .to_string();
        assert!(
            killed.contains("5 s") && killed.contains("DHCP release"),
            "{killed}"
        );
        let unseen = released(Ending::Unseen {
            status,
            exited_before: true,
            grace: grace::RELEASES_ON_SIGTERM,
            unlisted: oer_tools_os_process::ending::Unlisted::of(&std::io::Error::other(
                "the members cannot be listed",
            )),
        })
        .unwrap_err()
        .to_string();
        assert!(
            unseen.contains("5 s") && unseen.contains("DHCP release"),
            "{unseen}"
        );
    }
}
