use super::*;

#[test]
fn permanent_open_errors_and_unclassified_io_errors_are_not_retried() {
    let failures: [crate::Result<()>; 3] = [
        Err(serialport::Error::new(serialport::ErrorKind::InvalidInput, "invalid baud").into()),
        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into()),
        Err(std::io::Error::other("unclassified application failure").into()),
    ];
    for failure in failures {
        let mut calls = 0;
        let mut failure = Some(failure);
        let result = retry_transient(
            ATTEMPTS,
            &mut || {
                calls += 1;
                failure.take().expect("permanent failure was retried")
            },
            |_, _| panic!("permanent failure reset the device"),
        );
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }
}

#[test]
fn a_link_failure_is_retried_and_an_image_failure_is_not() {
    let mut calls = 0;
    let mut resets = Vec::new();
    let written = retry_transient(
        ATTEMPTS,
        &mut || {
            calls += 1;
            if calls == 1 {
                Err(FlashFailure {
                    port: "/dev/test".into(),
                    operation: "connect ROM loader",
                    source: espflash::Error::Connection(
                        std::io::Error::new(std::io::ErrorKind::TimedOut, "waiting for ROM sync")
                            .into(),
                    )
                    .into(),
                }
                .into())
            } else {
                Ok(calls)
            }
        },
        |attempt, _| resets.push(attempt),
    );
    assert_eq!(written.unwrap(), 2);
    assert_eq!(resets, [1]);

    let mut calls = 0;
    let refused = retry_transient(
        ATTEMPTS,
        &mut || -> crate::Result<()> {
            calls += 1;
            Err(espflash::Error::InvalidElf(
                std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into(),
            )
            .into())
        },
        |_, _| {},
    );
    assert!(refused.is_err());
    assert_eq!(calls, 1);
}

#[test]
fn a_link_that_keeps_failing_ends_after_the_last_attempt() {
    let mut calls = 0;
    let mut resets = 0;
    let result = retry_transient(
        ATTEMPTS,
        &mut || -> crate::Result<()> {
            calls += 1;
            Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into())
        },
        |_, _| resets += 1,
    );
    assert!(result.is_err());
    assert_eq!(calls, ATTEMPTS);
    assert_eq!(resets, ATTEMPTS - 1);
}

#[test]
fn a_start_by_power_leaves_the_chip_in_its_rom() {
    assert_eq!(
        After::of(oer_chips_family_facts::Start::Reset),
        After::HardReset
    );
    assert_eq!(
        After::of(oer_chips_family_facts::Start::PowerOn),
        After::StayInBootloader
    );
}

#[test]
fn connection_context_preserves_the_typed_cause_and_diagnostic() {
    let error = FlashFailure {
        port: "/dev/test".into(),
        operation: "connect ROM loader",
        source: espflash::Error::Connection(
            std::io::Error::new(std::io::ErrorKind::TimedOut, "waiting for ROM sync").into(),
        )
        .into(),
    };
    assert!(
        error
            .source()
            .unwrap()
            .downcast_ref::<espflash::Error>()
            .is_some()
    );
    assert!(transient_failure(&error));
    assert!(error.to_string().contains("waiting for ROM sync"));
    assert!(error.to_string().contains("/dev/test"));
    assert!(!transient_failure(&std::io::Error::from(
        std::io::ErrorKind::PermissionDenied
    )));
}

#[test]
fn two_ports_that_resolve_to_nothing_are_not_the_same_port() {
    let dev = tempfile::tempdir().unwrap();
    let tty = dev.path().join("ttyACM0");
    std::fs::write(&tty, "").unwrap();
    let link = dev.path().join("by-id-link");
    std::os::unix::fs::symlink(&tty, &link).unwrap();
    assert_eq!(same_port(&tty, &tty), Ok(true));
    assert_eq!(same_port(&tty, &link), Ok(true));
    // Gone, both: no match, never the first port enumerated.
    let gone = dev.path().join("ttyACM1");
    assert_eq!(same_port(&gone, &dev.path().join("ttyACM2")), Ok(false));
    assert_eq!(same_port(&gone, &tty), Ok(false));
    // A link that cannot be resolved is the refusal.
    let looping = dev.path().join("loop");
    std::os::unix::fs::symlink(&looping, &looping).unwrap();
    assert!(matches!(
        same_port(&tty, &looping),
        Err(crate::host::Unreadable::Path { path, .. }) if path == looping
    ));
}
