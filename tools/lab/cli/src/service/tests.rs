//! A leased command's end, with real children. The test binary plays every
//! process: `role` is a test that does nothing unless [`ROLE`] names a part.

use super::{Child, Ended, GRACE, Why, answer, supervise};
use oer_tools_os_process::ending::Ending;
use std::{io::Read as _, process::Command};

const ROLE: &str = "OER_TOOLS_LAB_CLI_TEST_ROLE";
/// What a role prints once the descendant it leaves runs.
const LEFT: &str = "left the descendant";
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
/// crate, its standard output a pipe whose read end the test holds.
fn this_binary(role: &str) -> oer_tools_os_process::Program {
    use oer_tools_os_process::Stream;
    let mut command = oer_tools_os_process::Program::new(std::env::current_exe().unwrap());
    command
        .args(ROLE_TEST)
        .env(ROLE, role)
        .stdout(Stream::piped())
        // A role's own report, a failure among them, is not this test's.
        .stderr(Stream::null());
    command
}

/// [`this_binary`] started by `std`: a descendant the role leaves behind,
/// which inherits the role's standard output and so holds the pipe's write
/// end while it lives.
fn this_binary_left(role: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(ROLE_TEST)
        .env(ROLE, role)
        .stderr(std::process::Stdio::null());
    command
}

/// Wait for nothing until the process is ended.
fn park_forever() -> ! {
    loop {
        std::thread::park();
    }
}

#[test]
fn role() {
    let Some(role) = std::env::var_os(ROLE) else {
        return;
    };
    match role.to_str().unwrap() {
        "parks" => park_forever(),
        "fails-leaving-a-descendant" => {
            // `spawn` returns once the descendant runs this binary: it holds
            // the standard output from here on.
            let mut descendant = this_binary_left("parks").spawn().unwrap();
            // The descendant runs and holds the output: the test reads this.
            println!("{LEFT} {}", descendant.id());
            // It runs: this does not wait, and the descendant is left.
            let _ = descendant.try_wait();
            panic!("this role ends by itself, as a failed test");
        }
        other => panic!("unknown role {other}"),
    }
}

#[test]
fn a_command_that_exits_leaving_a_descendant_answers_its_code_and_leaves_nothing() {
    let mut owned = oer_tools_os_process::owned::Child::spawn_with_grace(
        oer_tools_os_process::Parent::test_owner(),
        &mut this_binary("fails-leaving-a-descendant"),
        GRACE,
    )
    .unwrap();
    let mut output = owned.take_stdout().unwrap();
    let mut child = Child::Owned(owned);
    let ended = supervise(&mut child, || None).unwrap();
    assert!(
        matches!(ended, Ended::Exited(code, false) if code == std::process::ExitCode::from(FAILED)),
        "the command's own exit code"
    );
    // The end of the output is the proof that no process holds it: the
    // descendant, which never ends by itself, is gone. Were it left, this
    // read would not end.
    let mut read = String::new();
    output.read_to_string(&mut read).unwrap();
    // A descendant was made: without it the end would prove nothing.
    assert!(read.contains(&format!("{LEFT} ")), "{read}");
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
