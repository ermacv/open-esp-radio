use std::time::Duration;

use super::{Device, Dut, RECONNECT, Reconnect};
use crate::fakes::{FakeBoard, IMAGE, rts, unmoved};
use crate::finish::Board;

/// [`RECONNECT`] with `reopens` reopenings and no pause before each.
fn reopening(reopens: usize) -> Reconnect {
    Reconnect {
        reopens,
        pause: std::time::Duration::ZERO,
        ..RECONNECT
    }
}

/// The build of a test's image: the package's defaults.
fn defaults() -> oer_build_image_bundle::BuildChoice {
    oer_build_image_bundle::BuildChoice {
        features: Vec::new(),
        default_features: true,
        instrumentation: Vec::new(),
    }
}

#[test]
fn a_reset_counts_only_when_another_boot_answers() {
    let board = FakeBoard::new(vec![unmoved(rts(true, true))]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    let refused = dut.reset();
    assert!(
        refused
            .as_ref()
            .is_err_and(|reason| reason.contains("did not restart")),
        "{refused:?}"
    );
    // The device runs on, and its link serves the cases that follow.
    assert_eq!(
        dut.link()
            .and_then(oer_board_host_link::Link::running_boot_id),
        Some(100)
    );
}

#[test]
fn a_reset_into_a_new_boot_of_the_image_continues_on_it() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    assert_eq!(dut.reset().map(|boot| boot.boot_id), Ok(101));
}

#[test]
fn a_failed_reset_keeps_the_boot_a_later_reset_must_leave() {
    let board = FakeBoard::new(vec![unmoved(rts(true, true))]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    // The console stays silent past the wait: the reset fails without a link.
    board.image_up.set(false);
    assert!(dut.reset().is_err());
    assert!(dut.link().is_none());
    // Boot 100 answers the next reset, which did not restart it.
    board.image_up.set(true);
    let refused = dut.reset();
    assert!(
        refused
            .as_ref()
            .is_err_and(|reason| reason.contains("did not restart")),
        "{refused:?}"
    );
}

#[test]
fn a_boot_seen_without_its_hello_is_the_one_a_later_reset_must_leave() {
    let board = FakeBoard::new(vec![unmoved(rts(true, true))]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    // The device restarts into boot 101 during the reset, whose Hello is lost.
    board.boots.set(101);
    board.hellos_lost.set(1);
    assert!(dut.reset().is_err());
    assert_eq!(dut.last_boot(), Some(101));
    // Boot 101 answers the next reset, which did not restart it.
    let refused = dut.reset();
    assert!(
        refused
            .as_ref()
            .is_err_and(|reason| reason.contains("did not restart")),
        "{refused:?}"
    );
}

#[test]
fn a_restart_of_the_device_continues_on_its_new_boot_without_a_board_reset() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    // The device restarts by itself into boot 101.
    board.boots.set(101);
    assert_eq!(
        dut.follow_restart(100, Duration::ZERO)
            .map(|boot| boot.boot_id),
        Ok(101)
    );
    assert_eq!(board.resets.get(), 0);
}

/// A reset that leaves the device's USB alone closes no console: the link the case was on
/// hears the new boot before anybody follows it.
#[test]
fn a_restart_the_console_stayed_through_is_told_by_the_boot_the_case_was_on() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let (mut device, link) = oer_board_host_link::test_support::Device::new(100);
    device.hello(crate::fakes::hello());
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    device.reboot(101, crate::fakes::hello());
    device.unanswered();
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    assert_eq!(dut.last_boot(), Some(101));
    board.boots.set(101);
    assert_eq!(
        dut.follow_restart(100, Duration::ZERO)
            .map(|boot| boot.boot_id),
        Ok(101)
    );
    assert_eq!(board.resets.get(), 0);
}

/// The first frame of the new start shows that the device restarted, long before its Hello. The
/// console stayed, so what the start says in between is heard on it.
#[test]
fn what_a_start_says_before_its_hello_is_heard_by_who_follows_the_restart() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    let (mut device, link) = oer_board_host_link::test_support::Device::new(100);
    device.hello(crate::fakes::hello());
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    device.reboot_without_hello(101);
    device.unasked();
    assert!(link.left(100, RECONNECT.hello).unwrap().is_some());
    device.write(b"why the last one ended\n");
    device.hello(crate::fakes::hello());
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    // The board's console has the boot 100 still for who opens it again.
    assert_eq!(
        dut.follow_restart(100, Duration::ZERO)
            .map(|boot| boot.boot_id),
        Ok(101)
    );
    let heard = dut.heard();
    assert!(
        heard
            .iter()
            .any(|line| line.shown == "why the last one ended"),
        "{heard:?}"
    );
}

/// The new boot's Hello is lost after the case's link had heard that boot: the boot that a
/// later reset has to leave is the one heard last, and not the one the case was on.
#[test]
fn a_restart_followed_without_a_hello_keeps_the_boot_that_was_heard() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    let (mut device, link) = oer_board_host_link::test_support::Device::new(100);
    device.hello(crate::fakes::hello());
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    device.reboot(101, crate::fakes::hello());
    device.unanswered();
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    // Nobody is at the console for a while, and the one that is opened then says nothing.
    assert!(dut.follow_restart(100, Duration::from_nanos(1)).is_err());
    assert_eq!(dut.last_boot(), Some(101));
}

#[test]
fn a_device_that_did_not_restart_keeps_its_boot_and_link() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    let refused = dut.follow_restart(100, Duration::ZERO);
    assert!(
        refused
            .as_ref()
            .is_err_and(|reason| reason.contains("did not restart")),
        "{refused:?}"
    );
    assert_eq!(
        dut.link()
            .and_then(oer_board_host_link::Link::running_boot_id),
        Some(100)
    );
    assert_eq!(board.resets.get(), 0);
}

/// After the fatal path's software reset the device enumerates again: the
/// console opened first is the old one and closes, and the device is away
/// from USB for a while; the console opened again answers the new boot.
#[test]
fn a_restart_whose_first_console_closes_continues_on_the_reopened_one() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), reopening(5));
    board.boots.set(101);
    board.closing_links.set(1);
    board.absent.set(2);
    assert_eq!(
        dut.follow_restart(100, Duration::ZERO)
            .map(|boot| boot.boot_id),
        Ok(101)
    );
    assert_eq!(board.resets.get(), 0, "no reset of the board");
    assert_eq!(board.closing_links.get(), 0);
    assert_eq!(board.absent.get(), 0);
}

/// The device takes its console off USB and puts it back: the boot runs on, and another one is
/// no return.
#[test]
fn a_console_that_comes_back_continues_on_the_same_boot_alone() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), reopening(5));
    board.closing_links.set(1);
    board.absent.set(2);
    assert_eq!(dut.console_returned(100).map(|boot| boot.boot_id), Ok(100));
    board.boots.set(101);
    let other = dut.console_returned(100);
    assert!(
        other
            .as_ref()
            .is_err_and(|reason| reason.contains("another boot answered")),
        "{other:?}"
    );
    assert_eq!(dut.last_boot(), Some(101));
    // One that stays away is given up at the bound.
    board.absent.set(usize::MAX);
    assert!(dut.console_returned(101).is_err());
    assert_eq!(board.absent.get(), usize::MAX - 5);
    assert_eq!(board.resets.get(), 0, "no reset of the board");
}

/// The program before the image asked for the reset of the whole chip, which its first start
/// makes: the console opened with it closes, and the board is away for a while.
#[test]
fn an_opening_whose_console_closes_goes_on_with_the_boot_after_it() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    // The link of the opening itself, and the first one after it.
    board.closing_links.set(2);
    let link = board.connect().unwrap();
    board.absent.set(2);
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), reopening(5));
    assert_eq!(dut.opened().map(|boot| boot.boot_id), Ok(100));
    assert_eq!((board.closing_links.get(), board.absent.get()), (0, 0));
    assert_eq!(dut.last_boot(), Some(100));
    assert_eq!(board.resets.get(), 0, "no reset of the board");
    // A board that does not come back is given up at the bound.
    let mut gone = Dut::new(
        Some(board.connect().unwrap()),
        &board,
        IMAGE,
        defaults(),
        reopening(2),
    );
    board.closing_links.set(1);
    gone.link = Some(board.connect().unwrap());
    board.absent.set(9);
    let refused = gone.opened();
    assert!(
        refused
            .as_ref()
            .is_err_and(|reason| reason.contains("after the opening")),
        "{refused:?}"
    );
}

/// A power cycle takes the device from USB for a while: the console is opened again
/// until the new boot answers.
#[test]
fn a_power_cycle_continues_on_the_boot_after_it() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    let before = link.boot(RECONNECT.hello).unwrap().boot_id;
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), reopening(5));
    board.absent.set(2);
    assert_eq!(dut.power_cycle().map(|boot| boot.boot_id), Ok(before + 1));
    assert_eq!((board.resets.get(), board.absent.get()), (1, 0));
}

/// A device that never answers again: the reopenings' bound refuses, with
/// the last cause.
#[test]
fn a_restart_no_console_answers_is_refused_at_the_bound() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), reopening(3));
    board.boots.set(101);
    board.closing_links.set(2);
    board.absent.set(5);
    let refused = dut.follow_restart(100, Duration::ZERO);
    assert!(
        refused.as_ref().is_err_and(
            |reason| reason.contains("within 3 reopenings") && reason.contains("not on USB")
        ),
        "{refused:?}"
    );
    assert!(dut.link().is_none());
    assert_eq!(board.resets.get(), 0);
}

/// After the console's pad was cycled the device enumerates again on the
/// same boot: the first console closes, the device is away from USB, and
/// the reopened console answers the running boot.
/// Another boot on the reopened console is a restart, not a reopening.
/// With no running boot known there is nothing to continue on: refused,
/// nothing done, the link kept.
/// A console that never answers again: the bound refuses with the last
/// cause.
/// A link on boot 100 whose device sent a message nobody asked for before
/// its Hello, which the link has read.
fn link_with_an_unasked_message() -> oer_board_host_link::Link {
    let (mut device, link) = oer_board_host_link::test_support::Device::new(100);
    device.unasked();
    device.hello(crate::fakes::hello());
    std::thread::spawn(move || crate::fakes::answer(device, crate::fakes::Behavior::Mute));
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    link
}

/// The functions a test names an examination's addresses by.
fn images() -> Vec<oer_board_host_link::Functions> {
    vec![oer_board_host_link::Functions {
        label: "runtime",
        instructions: None,
        functions: vec![oer_board_host_link::Function {
            start: oer_portable_values_address_space::Address::of_field(
                "examined pc",
                crate::fakes::EXAMINED_PC - 4,
            )
            .unwrap(),
            size: 8,
            name: String::from("app::wait"),
        }],
    }]
}

#[test]
fn what_the_link_before_a_restart_counted_is_kept() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = link_with_an_unasked_message();
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    board.boots.set(101);
    assert_eq!(
        dut.follow_restart(100, Duration::ZERO)
            .map(|boot| boot.boot_id),
        Ok(101)
    );
    assert_eq!(
        dut.counts().lines(),
        ["boot 0000000000000064: 0 messages missing, 1 unawaited"]
    );
}

/// A case reads the lines of its device while it runs, over a link it let go, and the runner
/// prints them after it all the same.
#[test]
fn the_lines_a_case_reads_are_the_runner_s_too() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let (mut device, link) = oer_board_host_link::test_support::Device::new(100);
    device.write(b"a line of the start\n");
    device.hello(crate::fakes::hello());
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    let said = |lines: &[oer_board_host_link::LineShown]| {
        lines
            .iter()
            .filter(|line| line.shown.contains("a line of the start"))
            .count()
    };
    assert_eq!(said(dut.heard()), 1);
    board.boots.set(101);
    assert!(dut.follow_restart(100, Duration::ZERO).is_ok());
    assert_eq!(said(dut.heard()), 1);
    assert_eq!(said(&dut.take_said().lines), 1);
}

/// A reset whose boot says no Hello on any ask, nor on a console opened
/// anew: the board is examined before anything resets it again, and the
/// record names each hart's pc by the image's function.
#[test]
fn a_boot_that_says_no_hello_is_examined_before_anything_resets_it() {
    let board = FakeBoard::new(vec![rts(true, false)]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    let images = images();
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT).with_images(&images);
    let refused = dut.reset();
    assert!(
        refused
            .as_ref()
            .is_err_and(|reason| reason.contains("no Hello") && reason.contains("record")),
        "{refused:?}"
    );
    assert_eq!((board.resets.get(), board.examined.get()), (1, 1));
    let records = dut.take_records();
    assert_eq!(records.len(), 1, "{records:?}");
    let record = &records[0];
    assert_eq!(record["after"], "the reset");
    assert!(record["reopened"]["error"].is_string(), "{record}");
    assert_eq!(
        record["examination"]["harts"][0]["functions"]["pc"],
        serde_json::json!({"image": "runtime", "function": "app::wait"})
    );
    assert_eq!(
        record["examination"]["harts"][1]["unexamined"],
        "Target not examined yet"
    );
    assert_eq!(record["examination"]["reset_cause"], 3);
    // Taken once.
    assert!(dut.take_records().is_empty());
}

/// A reset whose boot's Hello is lost on every ask, and which answers a
/// console opened anew: the board is alive, so it is not examined; the
/// record keeps its link counters (what it wrote and dropped).
#[test]
fn a_board_that_answers_a_console_opened_anew_is_alive_and_tells_its_link_counters() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    board.hellos_lost.set(1);
    assert!(dut.reset().is_err());
    assert_eq!(board.examined.get(), 0);
    let records = dut.take_records();
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0]["reopened"]["boot"], format!("{:016x}", 101));
    assert_eq!(
        records[0]["reopened"]["link_health"],
        serde_json::json!({
            "tx_frames": crate::fakes::LINK_HEALTH.tx_frames,
            "tx_dropped": crate::fakes::LINK_HEALTH.tx_dropped,
            "rx_frames": crate::fakes::LINK_HEALTH.rx_frames,
        })
    );
}
