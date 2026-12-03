//! A leased command's end, with real children. The test binary plays every
//! process: `role` is a test that does nothing unless [`ROLE`] names a part.

use super::{Child, Ended, GRACE, Why, answer, supervise};
use oer_tools_os_process::ending::Ending;
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const ROLE: &str = "OER_TOOLS_LAB_CLI_TEST_ROLE";
const DIRECTORY: &str = "OER_TOOLS_LAB_CLI_TEST_DIRECTORY";
/// The exit code of a test binary whose test failed.
const FAILED: u8 = 101;

/// The arguments that run only the `role` test.
const ROLE_TEST: [&str; 4] = [
    "--exact",
    "service::tests::role",
    "--nocapture",
    "--test-threads=1",
];

/// This binary running only the `role` test as `role`, started by the
/// crate.
fn this_binary(role: &str, directory: &Path) -> oer_tools_os_process::Program {
    use oer_tools_os_process::Stream;
    let mut command = oer_tools_os_process::Program::new(std::env::current_exe().unwrap());
    command
        .args(ROLE_TEST)
        .env(ROLE, role)
        .env(DIRECTORY, directory)
        // A role's own report, a failure among them, is not this test's.
        .stdout(Stream::null())
        .stderr(Stream::null());
    command
}

/// [`this_binary`] started by `std`: a descendant the role leaves behind.
fn this_binary_left(role: &str, directory: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(ROLE_TEST)
        .env(ROLE, role)
        .env(DIRECTORY, directory)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command
}

/// The pid `path` holds, once it is there.
fn published_pid(path: PathBuf) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::read_to_string(&path).unwrap().parse().unwrap()
}

/// Whether process `pid` runs: it exists and is neither a zombie nor dead.
fn runs(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(')')
            .and_then(|(_, fields)| fields.split_whitespace().next())
            .is_some_and(|state| state != "Z" && state != "X")
    })
}

#[test]
fn role() {
    let Some(role) = std::env::var_os(ROLE) else {
        return;
    };
    let directory = PathBuf::from(std::env::var_os(DIRECTORY).unwrap());
    match role.to_str().unwrap() {
        "sleeps" => {
            let me = std::process::id().to_string();
            std::fs::write(directory.join("descendant.tmp"), me).unwrap();
            std::fs::rename(
                directory.join("descendant.tmp"),
                directory.join("descendant"),
            )
            .unwrap();
            std::thread::sleep(Duration::from_secs(120));
        }
        "fails-leaving-a-descendant" => {
            let mut descendant = this_binary_left("sleeps", &directory).spawn().unwrap();
            published_pid(directory.join("descendant"));
            // It runs: this does not wait, and the descendant is left.
            let _ = descendant.try_wait();
            panic!("this role ends by itself, as a failed test");
        }
        other => panic!("unknown role {other}"),
    }
}

#[test]
fn a_command_that_exits_leaving_a_descendant_answers_its_code_and_leaves_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let mut child = Child::Owned(
        oer_tools_os_process::owned::Child::spawn_with_grace(
            oer_tools_os_process::Parent::test_owner(),
            &mut this_binary("fails-leaving-a-descendant", directory.path()),
            GRACE,
        )
        .unwrap(),
    );
    let ended = supervise(&mut child, || None).unwrap();
    assert!(
        matches!(ended, Ended::Exited(code, false) if code == std::process::ExitCode::from(FAILED)),
        "the command's own exit code"
    );
    let descendant = published_pid(directory.path().join("descendant"));
    assert!(
        !runs(descendant),
        "the descendant outlived the command's end"
    );
}

/// The failure `answer` gave; `Ended` has no `Debug` for `unwrap_err`.
fn failure(answered: crate::Result<Ended>) -> String {
    match answered {
        Err(error) => error.to_string(),
        Ok(_) => panic!("answered an end, not a failure"),
    }
}

#[test]
fn a_failed_stop_keeps_the_revocation_and_the_unknown_state_beside_it() {
    use std::os::unix::process::ExitStatusExt as _;
    let unended = || Err::<Ending, _>(std::io::Error::other("no such process"));
    let revoked = failure(answer(Why::Revoked("preempted".to_owned()), unended()));
    assert_eq!(
        revoked,
        "the lease ended: preempted; and the command could not be ended: no such process"
    );
    let unknown = answer(
        Why::Unknown(std::io::Error::other("wait failed")),
        unended(),
    );
    assert_eq!(
        failure(unknown),
        "wait failed; and the command could not be ended: no such process"
    );
    for why in [Why::Exited, Why::Cancelled] {
        assert_eq!(failure(answer(why, unended())), "no such process");
    }
    let status = std::process::ExitStatus::from_raw(0);
    let ended = || Ok::<_, std::io::Error>(Ending::WithinGrace(status));
    assert!(matches!(
        answer(Why::Revoked("preempted".to_owned()), ended()),
        Ok(Ended::Revoked(reason)) if reason == "preempted"
    ));
    assert!(matches!(
        answer(Why::Cancelled, ended()),
        Ok(Ended::Cancelled)
    ));
    assert!(matches!(
        answer(Why::Exited, ended()),
        Ok(Ended::Exited(code, true)) if code == std::process::ExitCode::SUCCESS
    ));
    let unknown = answer(Why::Unknown(std::io::Error::other("wait failed")), ended());
    assert_eq!(failure(unknown), "wait failed");
}
