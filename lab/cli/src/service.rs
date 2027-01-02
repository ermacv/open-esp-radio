//! The LAB service as the stand's commands use it: every lease and every
//! hardware operation goes through it.

use oer_lab_client::{
    client::{Client, Running},
    protocol::{LeaseRequest, Operation},
};
use oer_lab_records::claims::Claim;

use oer_host_os_process::{
    ending::{EndFailed, Ending},
    grace::Grace,
};

use crate::Result;

#[cfg(test)]
mod tests;

/// How often a command asks again for its own run after the service
/// answered that it ends, and the pause before each ask: the socket starts
/// the published run once the old one's process ended.
const FOLLOW_ATTEMPTS: u32 = 20;
const FOLLOW_PAUSE: std::time::Duration = std::time::Duration::from_millis(250);
/// The pause between asks while a service of another protocol holds
/// something: a recovery takes seconds, a lease longer.
const BUSY_PAUSE: std::time::Duration = std::time::Duration::from_secs(2);

/// This command's connection to the service, served by this tree's run:
/// a service of another run or protocol that holds nothing ends for it, and
/// this tree's run is published and started; one that holds something
/// serves this command and says whose lease kept it; one of another
/// protocol that holds something is waited for, until it holds nothing.
pub(crate) fn client() -> Result<Client> {
    use oer_lab_client::client::Greeting;
    let name = std::env::args().collect::<Vec<_>>().join(" ");
    let fs = oer_host_os_files::Host;
    // Nothing is published where nobody will start it.
    if !oer_lab_model::units::installed(&fs, &crate::install::home()?)? && Client::stream().is_err()
    {
        return Err(
            "no laboratory is installed on this computer; `cargo fw` works on a board that is plugged into it, \
             and `cargo stand install` makes a laboratory of it"
                .into(),
        );
    }
    let tool = crate::install::tool_directory()?;
    let run = own_run(&fs)?;
    if !crate::run_dir::published(&fs, &tool)? {
        publish(&fs, &tool, &run)?;
    }
    let mut retired = 0;
    let mut waiting_for = None;
    while retired < FOLLOW_ATTEMPTS {
        match Client::greet(Client::stream()?, &name, Some(&run.id))? {
            Greeting::Served {
                client,
                run: serving,
                holder,
            } => {
                if let Some(holder) = holder {
                    eprintln!("stand: served by run {serving} of {holder}'s tree");
                }
                return Ok(client);
            }
            Greeting::Refused(reason) => return Err(reason.into()),
            Greeting::Retiring => {
                retired += 1;
                publish(&fs, &tool, &run)?;
                oer_host_os_process::sleep(FOLLOW_PAUSE)?;
            }
            // Another protocol, and the service holds something: wait for
            // it, as a lease waits in the queue; never a preemption.
            Greeting::Busy {
                protocol,
                run: serving,
                holder,
            } => {
                if waiting_for.as_ref() != Some(&holder) {
                    eprintln!(
                        "stand: the stand runs protocol {protocol} (run {serving}) for {holder}; \
                         this tree speaks {}: waiting for its release",
                        oer_lab_client::protocol::PROTOCOL
                    );
                    waiting_for = Some(holder);
                }
                oer_host_os_process::sleep(BUSY_PAUSE)?;
            }
        }
    }
    Err(format!(
        "the LAB service did not start this tree's run {} within {FOLLOW_ATTEMPTS} asks",
        run.id
    )
    .into())
}

/// This executable's run, with the files of the tree it was built from.
fn own_run(fs: &dyn oer_host_os_files::FileSystem) -> Result<crate::run_dir::Run> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    crate::run_dir::run(fs, &std::env::current_exe()?, &root)
}

/// Publish this executable's run below `tool`.
pub(crate) fn publish_own(tool: &std::path::Path) -> Result<()> {
    let fs = oer_host_os_files::Host;
    publish(&fs, tool, &own_run(&fs)?)
}

/// The variables that place the tool's directory, its lock's among them.
const PUBLISH_PLACED_BY: [&str; 2] = [oer_host_os_files::xdg::Base::Data.variable(), "HOME"];

/// Publish `run` below `tool`, one publisher at a time.
fn publish(
    fs: &dyn oer_host_os_files::FileSystem,
    tool: &std::path::Path,
    run: &crate::run_dir::Run,
) -> Result<()> {
    std::fs::create_dir_all(tool)?;
    let _publishing = oer_host_os_process::lock::FileLock::acquire(
        &tool.join("publish.lock"),
        oer_host_os_process::lock::Mode::Exclusive,
        oer_host_os_process::lock::Moved::Variables(&PUBLISH_PLACED_BY),
    )?;
    crate::run_dir::publish(fs, tool, run)
}

/// A lease of `claims` for `owner`'s `work`; it ends when the client drops.
pub(crate) fn lease(owner: String, work: String, claims: Vec<Claim>) -> Result<Client> {
    lease_of_one(owner, work, (claims, Vec::new())).map(|(client, _)| client)
}

/// The same with the one of `one_of` that comes free first, and what the lease holds.
pub(crate) fn lease_of_one(
    owner: String,
    work: String,
    (claims, one_of): (Vec<Claim>, Vec<Claim>),
) -> Result<(Client, Vec<Claim>)> {
    let mut client = client()?;
    let mut shown = oer_lab_client::shown::Shown::new("stand");
    let granted = client.acquire(
        LeaseRequest {
            owner,
            work,
            scenarios: Vec::new(),
            run: None,
            claims,
            one_of,
            maintenance: None,
            divisible: false,
        },
        &mut |waited| shown.hears(waited),
    )?;
    drop(shown);
    Ok((client, granted.claims))
}

/// How a leased command ended.
pub(crate) enum Ended {
    /// It exited with this code.
    Exited(std::process::ExitCode, bool),
    /// The service ended the lease, for this reason, and the command was
    /// stopped.
    Revoked(String),
    /// This command was cancelled and stopped its child.
    Cancelled,
}

/// Run `argv` as this command's child under `client`'s lease: it gets the
/// lease's token and `owner`, so the stand tools it runs join the lease
/// instead of queueing. It is stopped when the service ends the lease or
/// this command is cancelled. On a terminal it is the terminal's foreground
/// job with this command: it reads the terminal and Ctrl-C is its own
/// (`oer_host_os_process::foreground`). Otherwise it owns a process group, and
/// stopping it stops what it started; the owned child starts under `parent`.
pub(crate) fn command(
    parent: oer_host_os_process::Parent,
    client: &Client,
    ctx: &oer_build_repository_checkout::Checkout,
    argv: &[std::ffi::OsString],
    owner: &str,
) -> Result<Ended> {
    use std::io::IsTerminal as _;
    let (program, arguments) = argv.split_first().ok_or("the command is empty")?;
    let mut command = ctx.command(program);
    command
        .args(arguments)
        .env(oer_lab_client::owner::OWNER_ENV, owner)
        .env(
            oer_lab_client::protocol::LEASE_ENV,
            client.token().ok_or("the lease has no token")?,
        );
    let mut child = if std::io::stdin().is_terminal() {
        Child::Foreground(oer_host_os_process::foreground::Child::spawn(
            &mut command,
            GRACE,
        )?)
    } else {
        Child::Owned(oer_host_os_process::owned::Child::spawn_with_grace(
            parent,
            &mut command,
            GRACE,
        )?)
    };
    supervise(&mut child, || client.revoked())
}

/// How long a stopped command has to end before it is killed: it may be a
/// tool that ends a session on the stand.
const GRACE: Grace = oer_lab_client::grace::RUNS_A_SESSION_ENDER;

/// Why a leased command is ended.
enum Why {
    /// It exited by itself.
    Exited,
    Revoked(String),
    Cancelled,
    /// Its state could not be read.
    Unknown(std::io::Error),
}

/// Wait for `child` until it exits, `revoked` names a reason or this command
/// is cancelled; then end it by its stop, on every path, and answer how.
fn supervise(child: &mut Child, mut revoked: impl FnMut() -> Option<String>) -> Result<Ended> {
    let why = loop {
        match child.try_wait() {
            Ok(Some(_)) => break Why::Exited,
            Ok(None) => {}
            Err(error) => break Why::Unknown(error),
        }
        match revoked() {
            Some(reason) => break Why::Revoked(reason),
            None if oer_host_os_process::cancellation_requested() => break Why::Cancelled,
            None => std::thread::sleep(std::time::Duration::from_millis(200)),
        }
    };
    let ending = child.stop();
    match ending {
        Ok(Ending::Killed { grace, .. }) => eprintln!(
            "stand: the command did not end within its grace of {} s and was killed",
            grace.duration().as_secs()
        ),
        Ok(Ending::Unseen {
            grace, unlisted, ..
        }) => eprintln!(
            "stand: the command's group could not be listed ({}) and was killed at the end \
             of its grace of {} s",
            unlisted.error(),
            grace.duration().as_secs()
        ),
        Ok(Ending::ExitedBefore(_) | Ending::WithinGrace(_)) | Err(_) => {}
    }
    answer(why, ending)
}

/// How a leased command ended, from why it was ended and its stop's
/// answer. A revocation or an unreadable state whose stop failed too keeps
/// both; an exited or cancelled command whose stop failed is that failure.
fn answer<E>(why: Why, ending: std::result::Result<Ending, E>) -> Result<Ended>
where
    E: std::error::Error + Send + Sync + 'static,
{
    match (why, ending) {
        (Why::Unknown(error), Ok(_)) => Err(error.into()),
        (Why::Unknown(error), Err(end)) => {
            Err(format!("{error}; and the command could not be ended: {end}").into())
        }
        (Why::Revoked(reason), Err(end)) => Err(format!(
            "the lease ended: {reason}; and the command could not be ended: {end}"
        )
        .into()),
        (Why::Exited | Why::Cancelled, Err(end)) => Err(end.into()),
        (Why::Exited, Ok(ending)) => Ok(Ended::Exited(
            oer_host_os_process::exit_code(ending.status()),
            ending.status().success(),
        )),
        (Why::Revoked(reason), Ok(_)) => Ok(Ended::Revoked(reason)),
        (Why::Cancelled, Ok(_)) => Ok(Ended::Cancelled),
    }
}

/// A command run under a lease.
enum Child {
    Foreground(oer_host_os_process::foreground::Child),
    Owned(oer_host_os_process::owned::Child),
}

impl Child {
    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        match self {
            Self::Foreground(child) => child.try_wait(),
            Self::Owned(child) => child.try_wait(),
        }
    }

    /// End the command with the grace of its spawn.
    fn stop(&mut self) -> std::result::Result<Ending, EndFailed> {
        match self {
            Self::Foreground(child) => child.terminate(),
            Self::Owned(child) => child.stop(),
        }
    }
}

/// Run `operation` under `client`'s lease to its result.
/// End `client`'s lease after its work answered `code`: the end is
/// reported beside the work's result, and the code is the work's unless the
/// work passed and the end did not
/// ([`oer_lab_client::client::Ended::exit_code`]).
pub(crate) fn end_lease(
    client: &mut Client,
    code: std::process::ExitCode,
) -> std::process::ExitCode {
    let ended = client.release();
    if let Some(report) = ended.report() {
        eprintln!("stand: {report}");
    }
    ended.exit_code(code)
}

pub(crate) fn run(client: &mut Client, operation: Operation) -> Result<serde_json::Value> {
    Ok(client.run(operation, &mut std::io::sink(), None)?)
}

/// The lines of a console stream, each without its line ending; the mailbox
/// closes with the stream, after the error that ended a read, if one did.
pub(crate) fn lines(console: Running) -> oer_host_os_clock::Mailbox<std::io::Result<Vec<u8>>> {
    let (send, lines) = oer_host_os_clock::mailbox();
    std::thread::spawn(move || {
        use std::io::BufRead as _;
        for line in std::io::BufReader::new(console).split(b'\n') {
            let ended = line.is_err();
            let line = line.map(|mut line| {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                line
            });
            if send.send(line).is_err() || ended {
                break;
            }
        }
    });
    lines
}
