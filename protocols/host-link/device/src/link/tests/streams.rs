//! The streams that a host opened: what goes, for which credit, and in what order.

use oer_protocols_host_link_line::line;
use oer_protocols_host_link_wire::{Credit, write_asked};

use super::*;
use crate::serve::Opened;
use crate::test_messages::{Counted, Open, OpenOther, Opening};

crate::service! {
    enum Flowing (observer = Flow, commands = NoFlow) {
        Open(Open) => stream first (poll_first, next_first),
        OpenOther(OpenOther) => stream second (poll_second, next_second),
        Switch(Switch) => observe switch,
    }
}

impl Run<()> for NoFlow {
    type Answer<'c> = Infallible;
    type Trap = Infallible;
    async fn run(self, (): &mut ()) -> Ran<Infallible, Infallible> {
        match self {}
    }
}

/// Two streams: one counts its events, the other has the octets that lie here.
struct Flows {
    counted: u8,
    /// How many events of the first there are.
    first: u8,
    octets: Vec<u8>,
}

/// Streams that have something always.
const ENDLESS: Flows = Flows {
    counted: 0,
    first: u8::MAX,
    octets: Vec::new(),
};

impl Flow for Flows {
    fn first(&mut self, open: Open) -> Opened<Opening> {
        self.counted = 0;
        match open {
            Open::Stream => Opened::Stream(Opening),
            Open::Nothing => Opened::Nothing(Opening),
        }
    }
    fn poll_first(&mut self, _: &mut Context<'_>) -> Poll<()> {
        if self.counted < self.first {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
    fn next_first(&mut self) -> Option<Counted> {
        (self.counted < self.first).then(|| {
            self.counted += 1;
            Counted(self.counted)
        })
    }
    fn second(&mut self, OpenOther: OpenOther) -> Opened<Opening> {
        Opened::Stream(Opening)
    }
    fn poll_second(&mut self, _: &mut Context<'_>) -> Poll<()> {
        Poll::Ready(())
    }
    fn next_second(&mut self) -> Option<Octets<'_>> {
        Some(Octets(&self.octets))
    }
    fn switch(&mut self, Switch: Switch) -> Switched {
        Switched
    }
}

impl Host {
    /// Give credit for `events` more of the stream that `request` opened.
    fn credit(&self, request: u16, events: u16) {
        let credit = Asked::Credit(Credit {
            request: RequestNumber(request),
            events,
        });
        let mut place = [0; PLACE];
        let head = Head {
            start: 9,
            number: 0,
        };
        let frame = write_asked(&mut place, head, &credit).expect("room");
        self.octets(frame.to_vec());
    }
}

/// Runs the link over `flows` until `done`, and gives it time to say more than it may.
fn flowed(flows: &mut Flows, host: &Host, done: impl Fn(&Host) -> bool) {
    host.slow.set(true);
    let after = Cell::new(100);
    run_until::<Flowing, _, _>(flows, &mut (), host, |host| {
        if done(host) {
            after.set(after.get() - 1);
        }
        after.get() == 0
    });
}

/// The frames behind the Hello, without their numbers.
fn said(host: &Host) -> Vec<String> {
    host.frames()[1..]
        .iter()
        .map(|frame| frame.split_once(' ').unwrap().1.into())
        .collect()
}

#[test]
fn as_many_events_go_as_the_host_gave_credit_for() {
    let host = Host::default();
    host.send(1, Open::Stream);
    // One of an opening that there is not.
    host.credit(7, 5);
    host.credit(1, 1);
    host.credit(1, 2);
    flowed(&mut { ENDLESS }, &host, |host| host.frames().len() == 5);
    assert_eq!(
        said(&host),
        ["answer 1 []", "event 1 [1]", "event 1 [2]", "event 1 [3]"]
    );
}

#[test]
fn a_stream_says_nothing_before_it_is_opened_and_none_where_it_was_refused() {
    let host = Host::default();
    host.credit(1, 5);
    host.send(1, Open::Nothing);
    host.credit(1, 5);
    flowed(&mut { ENDLESS }, &host, |host| host.frames().len() == 2);
    assert_eq!(said(&host), ["answer 1 []"]);
}

/// What a host that is gone left of its credit is nobody's, also where the new one's number is
/// the same.
#[test]
fn a_stream_opened_again_begins_anew_and_without_credit() {
    let host = Host::default();
    host.send(1, Open::Stream);
    host.credit(1, 3);
    let again = Cell::new(false);
    flowed(&mut { ENDLESS }, &host, |host| {
        if host.frames().len() == 3 && !again.replace(true) {
            host.send(1, Open::Stream);
            host.credit(1, 1);
        }
        host.frames()
            .iter()
            .filter(|frame| frame.contains("answer"))
            .count()
            == 2
    });
    let said = said(&host);
    let opened = said.iter().rposition(|frame| frame == "answer 1 []");
    let opened = opened.expect("the second opening");
    assert!((2..4).contains(&opened), "{said:?}");
    assert_eq!(said[opened + 1..], ["event 1 [1]"]);
}

/// Two streams always have something, and so many events may go: a request that comes meanwhile
/// is answered behind the frame that is on its way, and the streams speak one after the other.
#[test]
fn an_answer_waits_for_one_event_and_the_streams_speak_in_turn() {
    let host = Host::default();
    host.send(1, Open::Stream);
    host.send(2, OpenOther);
    host.credit(1, 100);
    host.credit(2, 100);
    let asked = Cell::new(None);
    flowed(&mut { ENDLESS }, &host, |host| {
        let frames = host.frames();
        if frames.len() == 10 {
            host.send(3, Switch);
            asked.set(Some(frames.len()));
        }
        frames.len() >= 20
    });
    let said = said(&host);
    assert_eq!(said[..2], ["answer 1 []", "answer 2 []"]);
    let answered = said.iter().position(|frame| frame == "answer 3 []");
    // The Hello is not among them.
    let asked = asked.get().expect("the request was asked") - 1;
    assert!(answered.expect("an answer") <= asked + 1, "{said:?}");
    let events: Vec<_> = said
        .iter()
        .filter(|frame| frame.starts_with("event"))
        .map(|frame| &frame[..7])
        .collect();
    for pair in events.as_chunks::<2>().0 {
        assert_eq!(pair, &["event 1", "event 2"]);
    }
}

/// A line goes before an event, though the stream has one always.
#[test]
fn a_lane_speaks_before_a_stream() {
    let host = Host::default();
    host.send(1, Open::Stream);
    host.credit(1, 2);
    let clock = VirtualClock::<2>::default();
    let mut place = LanePlace::<2>::new(Logs::FromTheStart(Level::Info));
    let (mut lane, end) = place.split(text!("work"), &clock);
    let mut lanes = Lanes::new([end]);
    for number in 0..2_u8 {
        lane.say(Level::Info, || line!(Info, "{}", number));
    }
    run_with::<Flowing, _, _>(
        Before::NONE,
        &mut { ENDLESS },
        &mut (),
        &host,
        &mut lanes,
        |host| host.frames().len() == 6,
    );
    assert_eq!(
        said(&host),
        [
            "answer 1 []",
            "log 1 [1, 0]",
            "log 1 [1, 1]",
            "event 1 [1]",
            "event 1 [2]"
        ]
    );
}

/// An event that fits no frame would fit none again: its stream is closed, and it is counted.
#[test]
fn an_event_that_fits_no_frame_closes_its_stream() {
    let host = Host::default();
    host.send(1, OpenOther);
    host.credit(1, 9);
    host.send(2, GetLinkHealth);
    let asked = Cell::new(false);
    let mut flows = Flows {
        octets: vec![7; PLACE],
        ..ENDLESS
    };
    let after = Cell::new(100);
    flowed(&mut flows, &host, |host| {
        after.set(after.get() - 1);
        if after.get() == 0 && !asked.replace(true) {
            host.send(3, GetLinkHealth);
        }
        host.frames().len() == 4
    });
    let health = host.answer::<LinkHealth>(3).expect("an answer");
    assert_eq!(health.tx_dropped, 1);
}
