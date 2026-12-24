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
            .and_then(oer_hil_host_link::Link::running_boot_id),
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
    assert_eq!(dut.follow_restart(100).map(|boot| boot.boot_id), Ok(101));
    assert_eq!(board.resets.get(), 0);
}

/// A reset that leaves the device's USB alone closes no console: the link the case was on
/// hears the new boot before anybody follows it.
#[test]
fn a_restart_the_console_stayed_through_is_told_by_the_boot_the_case_was_on() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let (mut device, link) = oer_hil_host_link::test_support::Device::new(100);
    device.send(0, crate::fakes::hello());
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    device.reboot(101, crate::fakes::hello());
    device.unanswered();
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    assert_eq!(dut.last_boot(), Some(101));
    board.boots.set(101);
    assert_eq!(dut.follow_restart(100).map(|boot| boot.boot_id), Ok(101));
    assert_eq!(board.resets.get(), 0);
}

#[test]
fn a_device_that_did_not_restart_keeps_its_boot_and_link() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    let refused = dut.follow_restart(100);
    assert!(
        refused
            .as_ref()
            .is_err_and(|reason| reason.contains("did not restart")),
        "{refused:?}"
    );
    assert_eq!(
        dut.link()
            .and_then(oer_hil_host_link::Link::running_boot_id),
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
    assert_eq!(dut.follow_restart(100).map(|boot| boot.boot_id), Ok(101));
    assert_eq!(board.resets.get(), 0, "no reset of the board");
    assert_eq!(board.closing_links.get(), 0);
    assert_eq!(board.absent.get(), 0);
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
    let refused = dut.follow_restart(100);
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
#[test]
fn a_reopened_console_continues_on_the_running_boot() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), reopening(5));
    board.closing_links.set(1);
    board.absent.set(1);
    let reopened = dut.reopen_console();
    assert_eq!(
        reopened.map(|(boot, reopenings)| (boot.boot_id, reopenings)),
        Ok((100, 2))
    );
    assert_eq!(board.resets.get(), 0, "no reset of the board");
    assert_eq!(
        dut.link()
            .and_then(oer_hil_host_link::Link::running_boot_id),
        Some(100)
    );
}

/// Another boot on the reopened console is a restart, not a reopening.
#[test]
fn a_reopened_console_on_another_boot_is_refused_as_a_restart() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), reopening(5));
    board.boots.set(101);
    let refused = dut.reopen_console();
    assert!(
        matches!(refused, Err(super::Reopening::Restarted(_))),
        "{refused:?}"
    );
}

/// With no running boot known there is nothing to continue on: refused,
/// nothing done, the link kept.
#[test]
fn a_reopening_with_no_running_boot_known_is_refused() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let mut dut = Dut::new(None, &board, IMAGE, defaults(), reopening(5));
    // A connection would take this refusal: it stays untaken.
    board.absent.set(1);
    assert_eq!(dut.reopen_console(), Err(super::Reopening::NoRunningBoot));
    assert_eq!(board.absent.get(), 1, "no console was opened");
    assert_eq!(board.resets.get(), 0);
}

/// A console that never answers again: the bound refuses with the last
/// cause.
#[test]
fn a_console_that_does_not_come_back_is_refused_at_the_bound() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = board.connect().unwrap();
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), reopening(3));
    board.absent.set(5);
    let refused = dut.reopen_console();
    assert!(
        matches!(&refused, Err(super::Reopening::NoConsole(reason)) if reason.contains("within 3 reopenings")),
        "{refused:?}"
    );
    assert!(dut.link().is_none());
}

/// A link on boot 100 whose device sent a message nobody asked for before
/// its Hello, which the link has read.
fn link_with_an_unasked_message() -> oer_hil_host_link::Link {
    use oer_protocols_hil_protocol::base::{RejectReason, Rejected};
    let (mut device, link) = oer_hil_host_link::test_support::Device::new(100);
    device.send(0, Rejected(RejectReason::Busy));
    device.send(0, crate::fakes::hello());
    std::thread::spawn(move || crate::fakes::answer(device, crate::fakes::Behavior::Mute));
    assert_eq!(link.boot(RECONNECT.hello).unwrap().boot_id, 100);
    link
}

#[test]
fn what_the_link_before_a_restart_counted_is_kept() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = link_with_an_unasked_message();
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT);
    board.boots.set(101);
    assert_eq!(dut.follow_restart(100).map(|boot| boot.boot_id), Ok(101));
    assert_eq!(
        dut.counts().lines(),
        ["boot 0000000000000064: 0 messages missing, 1 unawaited"]
    );
}

#[test]
fn what_the_link_before_a_reopened_console_counted_is_kept_once_for_its_boot() {
    let board = FakeBoard::new(vec![rts(true, true)]);
    board.image_up.set(true);
    let link = link_with_an_unasked_message();
    let mut dut = Dut::new(Some(link), &board, IMAGE, defaults(), reopening(5));
    board.closing_links.set(1);
    assert_eq!(
        dut.reopen_console()
            .map(|(boot, reopenings)| (boot.boot_id, reopenings)),
        Ok((100, 1))
    );
    assert_eq!(
        dut.counts().lines(),
        ["boot 0000000000000064: 0 messages missing, 1 unawaited"]
    );
}

/// The functions a test names an examination's addresses by.
fn images() -> Vec<crate::examine::Image> {
    vec![crate::examine::Image {
        label: "runtime",
        functions: vec![crate::examine::Function {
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
            "notes_dropped": crate::fakes::LINK_HEALTH.notes_dropped,
            "rx_frames": crate::fakes::LINK_HEALTH.rx_frames,
        })
    );
}
