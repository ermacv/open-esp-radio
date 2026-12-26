use std::{thread, time::Duration};

use oer_protocols_host_link_wire::{Message, RejectReason, base::GetHello, messages};
use serde::{Deserialize, Serialize};

use crate::test_support::{Device, HELLO};
use crate::{CallError, LinkError, NOTES_CAPACITY, NotSent, Noted, OUTBOUND_CAPACITY};
use oer_portable_time_model::START;
use oer_portable_time_values::Instant;

messages! {
    endpoint Ping = "test/ping" => Pong;
    topic Pong = "test/pong";
    endpoint Blob = "test/blob" => Pong;
    endpoint Get = "test/get" => Octets<'a>;
    topic Octets<'p> = "test/octets";
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, postcard_schema::Schema)]
struct Ping(u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, postcard_schema::Schema)]
struct Pong(u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, postcard_schema::Schema)]
struct Blob([[u8; 25]; 8]);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, postcard_schema::Schema)]
struct Get;

/// A response that borrows its octets.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, postcard_schema::Schema)]
struct Octets<'p>(&'p [u8]);

/// The timeout of every wait: virtual, the link's clock moves only when
/// its device lets a wait go unanswered.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Answer the next request with a `Pong`: on the line after everything the
/// device wrote before, so its answer is the mark that the link read it.
fn pong(device: &mut Device) {
    let request = device.expect_request();
    device.send(request.request_id, &Pong(0));
}

#[test]
fn a_call_returns_its_typed_response_and_a_refusal_returns_its_reason() {
    let (mut device, link) = Device::new(7);
    device.hello(HELLO);
    let boot = link.boot(TIMEOUT).unwrap();
    assert_eq!((boot.boot_id, boot.hello.image), (7, HELLO.image));
    let server = thread::spawn(move || {
        let request = device.expect_request();
        assert_eq!((request.boot_id, request.key), (7, Ping::KEY));
        let Ping(value) = postcard::from_bytes(&request.payload).unwrap();
        // An unrelated message first: it does not answer the request.
        device.unasked();
        device.send(request.request_id, &Pong(value + 1));
        let request = device.expect_request();
        device.refuse(request.request_id, RejectReason::Busy);
        device
    });
    assert_eq!(link.call(&boot, Ping(41), TIMEOUT), Ok(Pong(42)));
    assert_eq!(
        link.call(&boot, Ping(1), TIMEOUT),
        Err(CallError::Rejected(RejectReason::Busy))
    );
    let _device = server.join().unwrap();
    assert_eq!(link.health().running.unwrap().missing, 0);
}

/// The link's time after `steps` of the asks' spacing.
fn after_asks(steps: u32) -> Instant {
    START.saturating_add(oer_os_clock::span(
        crate::hello_ask_spacing(TIMEOUT).saturating_mul(steps),
    ))
}

#[test]
fn a_missed_hello_is_asked_again_and_names_the_running_boot() {
    let (mut device, link) = Device::new(9);
    // The boot's own Hello was before the link opened.
    device.sequence = 3;
    let server = thread::spawn(move || {
        device.unanswered();
        let request = device.expect_request();
        assert_eq!((request.boot_id, request.key), (0, GetHello::KEY));
        let asked = device.now();
        device.hello(HELLO);
        (device, asked)
    });
    let boot = link.boot(TIMEOUT).unwrap();
    assert_eq!(boot.boot_id, 9);
    assert_eq!(link.health().running.unwrap().hello_asks, 1);
    // The host's call returned: the line closes, so the device's read ends.
    drop(link);
    let (_device, asked) = server.join().unwrap();
    // The first ask, after the first step.
    assert_eq!(asked, after_asks(1));
}

/// The first ask's answer is lost too; the second is answered, and the
/// boot is counted with the two asks it needed.
#[test]
fn a_hello_lost_and_the_second_ask_answered_counts_two_asks() {
    let (mut device, link) = Device::new(8);
    device.sequence = 2;
    let server = thread::spawn(move || {
        device.unanswered();
        let first = device.expect_request();
        assert_eq!((first.boot_id, first.key), (0, GetHello::KEY));
        let first_at = device.now();
        device.unanswered();
        let second = device.expect_request();
        assert_eq!((second.boot_id, second.key), (0, GetHello::KEY));
        assert_ne!(second.request_id, first.request_id);
        let second_at = device.now();
        device.hello(HELLO);
        (device, first_at, second_at)
    });
    let boot = link.boot(TIMEOUT).unwrap();
    assert_eq!(boot.boot_id, 8);
    assert_eq!(link.health().running.unwrap().hello_asks, 2);
    drop(link);
    let (_device, first_at, second_at) = server.join().unwrap();
    assert_eq!((first_at, second_at), (after_asks(1), after_asks(2)));
}

/// No answer to any ask: every ask goes out at its step, and `NoHello`
/// comes once, at the deadline after the last.
#[test]
fn no_answer_to_any_ask_gives_no_hello_once_after_the_last() {
    let (mut device, link) = Device::new(6);
    device.sequence = 1;
    let server = thread::spawn(move || {
        let mut asked = Vec::new();
        for _ in 0..crate::HELLO_ASKS {
            device.unanswered();
            let request = device.expect_request();
            assert_eq!((request.boot_id, request.key), (0, GetHello::KEY));
            asked.push(device.now());
        }
        device.unanswered();
        (device, asked)
    });
    assert_eq!(link.boot(TIMEOUT), Err(LinkError::NoHello));
    // The host's call returned: the line closes, and an ask that did not
    // come fails the device's expectation instead of waiting on.
    drop(link);
    let (device, asked) = server.join().unwrap();
    assert_eq!(
        asked,
        (1..=crate::HELLO_ASKS).map(after_asks).collect::<Vec<_>>()
    );
    assert_eq!(
        device.now(),
        START.saturating_add(oer_os_clock::span(TIMEOUT))
    );
}

/// A boot whose Hello is lost shows by another frame that it runs, and not who it is: asked, it
/// does not say, and the link names nobody.
#[test]
fn a_boot_that_does_not_say_who_it_is_is_not_named() {
    let (mut device, link) = Device::new(4);
    device.unasked();
    device.unanswered();
    let server = thread::spawn(move || {
        // Every GetHello goes unanswered too.
        for ask in 1..=crate::HELLO_ASKS {
            let request = device.expect_request();
            assert_eq!(request.key, GetHello::KEY);
            if ask < crate::HELLO_ASKS {
                device.unanswered();
            }
        }
        device.unanswered();
        device
    });
    assert_eq!(link.boot(TIMEOUT), Err(LinkError::NoHello));
    assert_eq!((link.running_boot_id(), link.health().boots), (None, 1));
    drop(link);
    let device = server.join().unwrap();
    assert_eq!(
        device.now(),
        START.saturating_add(oer_os_clock::span(TIMEOUT))
    );
}

#[test]
fn no_response_leaves_the_request_unconfirmed_and_a_late_one_answers_nothing_else() {
    let (mut device, link) = Device::new(5);
    device.hello(HELLO);
    let boot = link.boot(TIMEOUT).unwrap();
    let (first, late) = thread::scope(|scope| {
        let call = scope.spawn(|| link.call(&boot, Ping(1), TIMEOUT));
        let late = device.expect_request();
        device.unanswered();
        (call.join().unwrap(), late)
    });
    let Err(CallError::Unconfirmed { request_id }) = first else {
        panic!("{first:?}");
    };
    assert_eq!(late.request_id, request_id);
    assert_eq!(
        device.now(),
        START.saturating_add(oer_os_clock::span(TIMEOUT))
    );
    device.send(request_id, &Pong(100));
    let server = thread::spawn(move || {
        let request = device.expect_request();
        device.send(request.request_id, &Pong(2));
        device
    });
    assert_eq!(link.call(&boot, Ping(1), TIMEOUT), Ok(Pong(2)));
    let _device = server.join().unwrap();
}

#[test]
fn a_running_boot_says_again_who_it_is_and_another_one_says_so() {
    let (mut device, link) = Device::new(12);
    device.hello(HELLO);
    let boot = link.boot(TIMEOUT).unwrap();
    let server = thread::spawn(move || {
        let request = device.expect_request();
        assert_eq!((request.boot_id, request.key), (12, GetHello::KEY));
        device.hello(HELLO);
        let request = device.expect_request();
        device.refuse(request.request_id, RejectReason::BootId);
        let _request = device.expect_request();
        device.reboot(13, HELLO);
        device
    });
    assert_eq!(link.hello_again(&boot, TIMEOUT), Ok(boot.hello));
    assert_eq!(
        link.hello_again(&boot, TIMEOUT),
        Err(CallError::Rejected(RejectReason::BootId))
    );
    assert_eq!(
        link.hello_again(&boot, TIMEOUT),
        Err(CallError::Rebooted { boot_id: Some(13) })
    );
    let _device = server.join().unwrap();
    assert_eq!(link.health().past[0].unawaited, 0);
}

#[test]
fn a_response_that_borrows_its_octets_is_read_from_what_came() {
    let (mut device, link) = Device::new(3);
    device.hello(HELLO);
    let boot = link.boot(TIMEOUT).unwrap();
    let server = thread::spawn(move || {
        for octets in [&[7; 300][..], &[]] {
            let request = device.expect_request();
            device.send(request.request_id, &Octets(octets));
        }
        device
    });
    let told = link.call_told(&boot, Get, TIMEOUT).unwrap();
    assert_eq!(told.read(), Ok(Octets(&[7; 300])));
    let told = link.call_told(&boot, Get, TIMEOUT).unwrap();
    assert_eq!(told.read(), Ok(Octets(&[])));
    let _device = server.join().unwrap();
}

#[test]
fn another_boot_ends_the_requests_of_the_earlier_one() {
    let (mut device, link) = Device::new(5);
    device.hello(HELLO);
    let boot = link.boot(TIMEOUT).unwrap();
    let server = thread::spawn(move || {
        let _request = device.expect_request();
        device.reboot(6, HELLO);
        device
    });
    assert_eq!(
        link.call(&boot, Ping(1), TIMEOUT),
        Err(CallError::Rebooted { boot_id: Some(6) })
    );
    let _device = server.join().unwrap();
    let rebooted = link.boot(TIMEOUT).unwrap();
    assert_eq!(rebooted.boot_id, 6);
    assert_eq!(link.health().boots, 2);
}

/// A device leaves its boot by another boot's frame and by the end of its line, and by
/// nothing else.
#[test]
fn a_boot_is_left_by_the_next_one_or_by_the_end_of_the_line() {
    let (mut device, link) = Device::new(1);
    device.hello(HELLO);
    assert_eq!(link.boot(TIMEOUT).unwrap().boot_id, 1);
    device.unasked();
    assert_eq!(link.left(1, Duration::ZERO), Ok(None));
    device.reboot(2, HELLO);
    assert!(matches!(link.left(1, TIMEOUT), Ok(Some(_))));
    assert_eq!(link.left(2, Duration::ZERO), Ok(None));
    drop(device);
    assert!(matches!(link.left(2, TIMEOUT), Ok(Some(_))));
}

#[test]
fn a_new_boot_keeps_the_ended_boot_s_counters_and_starts_its_own() {
    let (mut device, link) = Device::new(1);
    device.hello(HELLO);
    let first = link.boot(TIMEOUT).unwrap();
    for _ in 0..5 {
        device.unasked();
    }
    let server = thread::spawn(move || {
        // The request of boot 1 ends with it.
        let _request = device.expect_request();
        device.reboot(2, HELLO);
        device.unasked();
        pong(&mut device);
        device
    });
    assert_eq!(
        link.call(&first, Ping(0), TIMEOUT),
        Err(CallError::Rebooted { boot_id: Some(2) })
    );
    let second = link.boot(TIMEOUT).unwrap();
    assert_eq!(second.boot_id, 2);
    assert_eq!(link.call(&second, Ping(1), TIMEOUT), Ok(Pong(0)));
    let _device = server.join().unwrap();
    let health = link.health();
    assert_eq!(health.running.map(|running| running.unawaited), Some(1));
    assert_eq!(health.past.len(), 1);
    assert_eq!(
        (health.past[0].boot_id, health.past[0].unawaited),
        (Some(1), 5)
    );
}

#[test]
fn a_full_outbound_queue_refuses_a_request_before_it_leaves() {
    let (mut device, link) = Device::new(3);
    device.hello(HELLO);
    let boot = link.boot(TIMEOUT).unwrap();
    // The device reads nothing: the socket fills, then the queue.
    let mut refused = None;
    for attempt in 0..100_000 {
        match link.call(&boot, Blob([[0xa5; 25]; 8]), Duration::ZERO) {
            Err(CallError::Unconfirmed { .. }) => {}
            Err(CallError::NotSent(reason)) => {
                refused = Some((attempt, reason));
                break;
            }
            other => panic!("{other:?}"),
        }
    }
    let (attempt, reason) = refused.expect("the queue never filled");
    assert_eq!(reason, NotSent::QueueFull);
    assert!(attempt >= OUTBOUND_CAPACITY, "{attempt}");
    drop(device);
}

#[test]
fn diagnostic_lines_beyond_the_ring_are_counted_as_lost() {
    let (mut device, link) = Device::new(3);
    device.hello(HELLO);
    let boot = link.boot(TIMEOUT).unwrap();
    let server = thread::spawn(move || {
        // The boot's beginning and its Hello are kept too.
        for _ in 0..NOTES_CAPACITY + 5 - 2 {
            device.write(b"OER-DIAG:garbled\n");
        }
        pong(&mut device);
        device
    });
    assert_eq!(link.call(&boot, Ping(0), TIMEOUT), Ok(Pong(0)));
    let _device = server.join().unwrap();
    assert_eq!(link.health().notes_lost, 5);
    let notes = link.take_notes();
    assert_eq!((notes.said.len(), notes.lost), (NOTES_CAPACITY, 5));
    assert!(
        notes
            .said
            .iter()
            .all(|noted| matches!(noted, Noted::Said(heard) if heard.is_a_flaw()))
    );
    assert_eq!(link.take_notes().lost, 0);
}

#[test]
fn missing_messages_are_counted_and_one_that_comes_again_answers_nothing() {
    let (mut device, link) = Device::new(3);
    device.hello(HELLO);
    let boot = link.boot(TIMEOUT).unwrap();
    device.sequence = 4;
    device.unasked();
    device.sequence = 4;
    device.unasked();
    let server = thread::spawn(move || {
        pong(&mut device);
        device
    });
    assert_eq!(link.call(&boot, Ping(0), TIMEOUT), Ok(Pong(0)));
    let _device = server.join().unwrap();
    let health = link.health();
    let running = health.running.unwrap();
    assert_eq!((running.missing, running.unawaited), (3, 1));
    assert_eq!(health.counters.repeated, 1);
}

#[test]
fn an_answer_that_is_not_its_request_s_is_an_error_not_a_silent_skip() {
    let (mut device, link) = Device::new(3);
    device.hello(HELLO);
    let boot = link.boot(TIMEOUT).unwrap();
    let server = thread::spawn(move || {
        let request = device.expect_request();
        // A number of five octets that are all to be followed by another.
        device.send(request.request_id, &Blob([[0xff; 25]; 8]));
        device
    });
    assert_eq!(
        link.call(&boot, Ping(0), TIMEOUT),
        Err(CallError::Payload { path: "test/pong" })
    );
    let _device = server.join().unwrap();
}

#[test]
fn the_reserved_boot_identity_fails_the_link() {
    let (mut device, link) = Device::new(0);
    device.hello(HELLO);
    assert!(matches!(link.boot(TIMEOUT), Err(LinkError::Protocol(_))));
}

#[test]
fn a_posted_request_s_response_waits_while_other_messages_arrive() {
    let (mut device, link) = Device::new(9);
    device.hello(HELLO);
    let boot = link.boot(TIMEOUT).unwrap();
    let server = thread::spawn(move || {
        let request = device.expect_request();
        let Ping(value) = postcard::from_bytes(&request.payload).unwrap();
        // A message while the posted request runs, then its answer, then
        // the answer to the call made meanwhile.
        device.unasked();
        device.send(request.request_id, &Pong(value + 1));
        pong(&mut device);
        device
    });
    let posted = link.post(&boot, Ping(9)).unwrap();
    // Nobody waits for the posted request while the link serves another.
    assert_eq!(link.call(&boot, Ping(20), TIMEOUT), Ok(Pong(0)));
    assert_eq!(link.health().running.unwrap().unawaited, 1);
    assert_eq!(link.wait(&boot, posted, Duration::ZERO), Ok(Pong(10)));
    drop(server.join().unwrap());
}
