use std::thread;

use oer_board_host_link::test_support::Device;

use oer_protocols_hil_protocol::DeviceTime;

use super::*;
use crate::run::{self, Verdict};
use crate::tests::{SCENARIO, hello};
use crate::{Case, fakes};

const SECOND: u64 = 1_000_000;

/// An answer asked for at `asked` and here at `came`, in microseconds of this computer, with `device` of the device's.
fn look(asked: u64, came: u64, device: u64) -> Look {
    let at = |micros| {
        Instant::EPOCH.saturating_add(oer_portable_time_values::Duration::from_micros(micros))
    };
    Look {
        asked: at(asked),
        came: at(came),
        device,
    }
}

/// What the two answers of one boot come to.
fn stepped(first: Look, second: Look) -> Option<String> {
    let mut clocks = Clocks::default();
    assert_eq!(clocks.take(7, first), None);
    clocks.take(7, second).expect("two of one boot").stepped
}

/// Two hours, and crystals that part by a hundred parts of a million.
#[test]
fn a_clock_that_goes_as_ours_did_not_step() {
    let hours = 7_200 * SECOND;
    for apart in [0, hours / 10_000] {
        let first = look(0, 300, 40 * SECOND);
        for there in [hours - apart, hours + apart] {
            let second = look(hours, hours + 300, 40 * SECOND + there);
            assert_eq!(stepped(first, second), None);
        }
    }
}

/// Nobody knows when on its way an answer was made: all of it is allowed for, and no more.
#[test]
fn an_answer_that_came_late_is_no_step() {
    let (quick, minute) = (look(0, 300, 0), 60 * SECOND);
    // The second was made as it was asked for, and as it came.
    for made in [minute, minute + 8 * SECOND] {
        let late = look(minute, minute + 8 * SECOND, made);
        assert_eq!(stepped(quick, late), None, "{made}");
    }
    for made in [0, 8 * SECOND] {
        let late = look(0, 8 * SECOND, made);
        let quick = look(minute, minute + 300, minute);
        assert_eq!(stepped(late, quick), None, "{made}");
    }
    let past = look(minute, minute + 2 * SECOND, minute - 4_194_304);
    assert!(stepped(quick, past).is_some());
}

/// The bits 26, 28 and 36 of a count of 16 MHz are 4.2, 16.8 and 4 295 seconds.
#[test]
fn a_step_is_told_with_its_way_and_the_bits_that_make_it() {
    let step = 4_194_304;
    let (start, minute) = (5_000 * SECOND, 60 * SECOND);
    let after = |there| {
        let told = stepped(look(0, 300, start), look(minute, minute + 300, there));
        told.expect("a step")
    };
    let back = after(start + minute - step);
    assert!(back.contains("went back by 4.19"), "{back}");
    assert!(back.contains("1 times 4.194304 s, bits 26 of"), "{back}");
    let lost = (1 + 4 + 1_024) * step;
    let back = after(start + minute - lost);
    assert!(
        back.contains("1029 times 4.194304 s, bits 26, 28, 36 of"),
        "{back}"
    );
    let ahead = after(start + minute + 2 * step);
    assert!(
        ahead.contains("went ahead by 8.38") && ahead.contains("bits 27 of"),
        "{ahead}"
    );
    let other = after(start + minute - 2 * SECOND);
    assert!(other.contains("no sum of bits 26"), "{other}");
}

#[test]
fn a_boot_is_compared_with_itself_alone_and_a_step_is_told_once() {
    let mut clocks = Clocks::default();
    assert_eq!(clocks.take(7, look(0, 300, 900 * SECOND)), None);
    assert_eq!(clocks.take(8, look(SECOND, SECOND + 300, 0)), None);
    let gone = |of: Option<Passed>| of.expect("two of one boot").stepped.is_some();
    let second = |at: u64, there| look(at * SECOND, at * SECOND + 300, there);
    assert!(!gone(clocks.take(8, second(11, 10 * SECOND))));
    assert!(gone(clocks.take(8, second(21, 5 * SECOND))));
    assert!(!gone(clocks.take(8, second(31, 15 * SECOND))));
}

/// Run a case over a device that answers a question for its time with the next of `times`, and with none
/// behind them.
fn ran(times: &'static [Option<u64>]) -> Verdict {
    let (mut device, link) = Device::new(7);
    let server = thread::spawn(move || {
        let mut times = times.iter();
        device.hello(hello());
        while let Some(request) = device.request() {
            if request.decode() == Some(GetTime) {
                match times.next() {
                    Some(&micros) => device.send(request.request_id, &DeviceTime { micros }),
                    None => device.unanswered(),
                }
            } else if request.decode() == Some(oer_protocols_hil_protocol::GetStackDepths) {
                let harts = Default::default();
                let depths = oer_protocols_hil_protocol::StackDepths { harts };
                device.send(request.request_id, &depths);
            } else if request.decode() == Some(oer_protocols_hil_protocol::GetUnservedLines) {
                let harts = [0; 2];
                let lines = oer_protocols_hil_protocol::UnservedLines { harts };
                device.send(request.request_id, &lines);
            } else {
                crate::tests::answer_one(&mut device, &request);
            }
        }
    });
    let board = fakes::FakeBoard::new(Vec::new());
    let bounds = crate::stacks::Bounds::of(&Default::default(), &[]);
    let mut dut = [crate::tests::dut(link, &board).with_bounds(bounds)];
    let case = Case {
        name: "case",
        within: Duration::from_secs(60),
        run: |_| Ok(()),
    };
    let outcomes = run::cases(
        &mut dut,
        &SCENARIO,
        (&[&case], None),
        &fakes::NO_EQUIPMENT,
        &mut Vec::new(),
        &mut Vec::new(),
    )
    .outcomes;
    drop(dut);
    server.join().expect("the device");
    outcomes[0].verdict.clone()
}

/// No time passes here between the two questions.
#[test]
fn a_step_fails_its_case_and_a_device_that_does_not_answer_does_not() {
    assert_eq!(
        ran(&[Some(90 * SECOND), Some(90 * SECOND)]),
        Verdict::Passed
    );
    let Verdict::Failed(reason) = ran(&[Some(90 * SECOND), Some(90 * SECOND - 4_194_304)]) else {
        panic!("the step passed");
    };
    assert!(reason.contains("the device's clock went back"), "{reason}");
    assert_eq!(ran(&[Some(90 * SECOND)]), Verdict::Passed);
    // It says that it has no time, which is no zero.
    assert_eq!(ran(&[Some(90 * SECOND), None]), Verdict::Passed);
    assert_eq!(ran(&[None, Some(90 * SECOND)]), Verdict::Passed);
    assert_eq!(ran(&[]), Verdict::Passed);
}
