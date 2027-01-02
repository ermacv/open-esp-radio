//! What a network's routers are told of the groups that are heard here.

extern crate std;

use std::vec;
use std::vec::Vec;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_network_wire::address::{Ipv4Address, Ipv4Group};
use oer_protocols_network_wire::checksum::Checksum;
use oer_protocols_network_wire::ip::{IpProtocol, Ipv4Header};

use super::{
    Dropped, GATEWAY, Hearing, LOCAL, OUR_IP, at, best_effort, filled, run_hearing, send_next,
};
use crate::{NetEvent, QueryDrop, Remote};

const ONE: [u8; 4] = [239, 1, 2, 3];
const OTHER: [u8; 4] = [224, 0, 0, 251];
const ALL_HOSTS: [u8; 4] = [224, 0, 0, 1];
const ALL_ROUTERS: [u8; 4] = [224, 0, 0, 2];
const REPORTS: [u8; 4] = [224, 0, 0, 22];

const IS_EXCLUDE: u8 = 2;
const TO_INCLUDE: u8 = 3;
const TO_EXCLUDE: u8 = 4;
const REPORT_2: u8 = 0x16;
const LEAVE_2: u8 = 0x17;

/// Where a message went, and what it says of which groups: by a record's type, or by its own in version 2.
type Said = ([u8; 4], Vec<(u8, [u8; 4])>);

fn group(address: [u8; 4]) -> Ipv4Group {
    Ipv4Group::new(Ipv4Address::new(address)).unwrap()
}

/// RFC 9776, 4: each message lives for one network, has the precedence of the network's control and the routers' option.
fn said(frame: &[u8]) -> Said {
    let (header, packet) = EthernetHeader::parse(frame).unwrap();
    let ip = Ipv4Header::parse(packet).unwrap();
    assert_eq!(ip.protocol(), IpProtocol::new(2));
    assert_eq!((packet[0], packet[1], packet[8]), (0x46, 0xC0, 1));
    assert_eq!(packet[20..24], [0x94, 4, 0, 0]);
    assert!(Checksum::new().with(&packet[..24]).verifies());
    assert_eq!(ip.source(), Ipv4Address::new(OUR_IP));
    let to = ip.destination();
    assert_eq!(header.destination, group(to.octets()).station().get());
    let message = ip.payload();
    assert!(Checksum::new().with(message).verifies());
    let of = |record: &[u8]| (record[0], <[u8; 4]>::try_from(&record[4..8]).unwrap());
    let groups = if message[0] == 0x22 {
        assert_eq!(usize::from(message[7]) * 8 + 8, message.len());
        message[8..].chunks(8).map(of).collect()
    } else {
        assert_eq!(message.len(), 8);
        vec![of(message)]
    };
    (to.octets(), groups)
}

/// All that goes at `now`.
fn goes<B>(stack: &mut Hearing<'_, B>, now: Instant) -> Vec<Said> {
    stack.tick(now, &mut Dropped::default());
    while stack.poll_demand(now).is_some() {
        send_next(stack, now).unwrap();
    }
    let sent = core::mem::take(&mut stack.port_mut().sent);
    sent.iter().map(|frame| said(frame)).collect()
}

/// All that goes from `from` on until nothing is due within `whole`, each with its time.
fn goes_until<B>(
    stack: &mut Hearing<'_, B>,
    from: Instant,
    whole: Duration,
) -> Vec<(Instant, Said)> {
    let mut all = Vec::new();
    let mut now = from;
    for _ in 0..64 {
        all.extend(goes(stack, now).into_iter().map(|said| (now, said)));
        match stack.poll_deadline() {
            Some(next) if next <= from.saturating_add(whole) => {
                assert!(next > now, "what is due is done");
                now = next;
            }
            _ => return all,
        }
    }
    panic!("it never ends");
}

/// A query to `destination`, of the octets `message`, with the routers' option or without it.
fn query(destination: [u8; 4], message: &[u8], option: &[u8]) -> Vec<u8> {
    let mut message = message.to_vec();
    let sum = Checksum::new().with(&message).finish();
    message[2..4].copy_from_slice(&sum.to_be_bytes());
    let header = 20 + option.len();
    let mut packet = vec![0; header];
    packet[0] = 0x40 + u8::try_from(header / 4).unwrap();
    packet[3] = u8::try_from(header + message.len()).unwrap();
    packet[8] = 1;
    packet[9] = 2;
    packet[12..16].copy_from_slice(&GATEWAY);
    packet[16..20].copy_from_slice(&destination);
    packet[20..].copy_from_slice(option);
    let sum = Checksum::new().with(&packet).finish();
    packet[10..12].copy_from_slice(&sum.to_be_bytes());
    let station = group(destination).station().get();
    let mut frame = station.octets().to_vec();
    frame.extend([2, 0, 0, 0, 0, 9, 8, 0]);
    frame.extend(packet);
    frame.extend(message);
    frame
}

const ALERT: [u8; 4] = [0x94, 4, 0, 0];

/// A general query of version 3, or one for a group, that leaves `tenths` for the answer.
fn third(of: Option<[u8; 4]>, tenths: u8) -> Vec<u8> {
    let [a, b, c, d] = of.unwrap_or([0; 4]);
    let message = [0x11, tenths, 0, 0, a, b, c, d, 2, 125, 0, 0];
    query(of.unwrap_or(ALL_HOSTS), &message, &ALERT)
}

fn second(tenths: u8) -> Vec<u8> {
    query(ALL_HOSTS, &[0x11, tenths, 0, 0, 0, 0, 0, 0], &ALERT)
}

macro_rules! input {
    ($stack:expr, $now:expr, $frame:expr) => {{
        let mut dropped = Dropped::default();
        $stack.input($now, &$frame, &mut dropped);
        dropped.0
    }};
}

const SECOND: Duration = Duration::from_secs(1);

/// RFC 9776, 5.1, 8.1 and 8.11: at once, and once more within a second. What changes meanwhile goes at once, beside what is
/// still owed.
#[test]
fn a_change_is_told_twice() {
    run_hearing::<4>(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        stack.join_group(&socket, group(ONE)).unwrap();
        let heard = (REPORTS, vec![(TO_EXCLUDE, ONE)]);
        let all = goes_until(stack, at(0), SECOND);
        let times: Vec<_> = all.iter().map(|(now, _)| *now).collect();
        assert!(times[0] == at(0) && times[1] > at(0) && times[1] <= at(1000));
        assert_eq!(
            all.into_iter().map(|(_, said)| said).collect::<Vec<_>>(),
            [heard.clone(), heard.clone()]
        );
        assert_eq!(stack.poll_deadline(), None);

        stack.join_group(&socket, group(OTHER)).unwrap();
        let other = (REPORTS, vec![(TO_EXCLUDE, OTHER)]);
        assert_eq!(goes(stack, at(2000)), [other]);
        stack.leave_group(&socket, group(ONE)).unwrap();
        let both = (REPORTS, vec![(TO_INCLUDE, ONE), (TO_EXCLUDE, OTHER)]);
        assert_eq!(goes(stack, at(2000)), [both]);
        let left = (REPORTS, vec![(TO_INCLUDE, ONE)]);
        let rest = goes_until(stack, at(2000), SECOND);
        assert_eq!(
            rest.into_iter().map(|(_, said)| said).collect::<Vec<_>>(),
            [left]
        );
    });
}

/// RFC 9776, 3.2: the interface's state is of all its sockets, and nobody tells of the group of all hosts (5).
#[test]
fn a_group_is_told_once_for_all_its_sockets() {
    run_hearing::<4>(|stack| {
        let one = stack.open(5000, best_effort()).unwrap();
        let other = stack.open(5001, best_effort()).unwrap();
        stack.join_group(&one, group(ALL_HOSTS)).unwrap();
        stack.leave_group(&one, group(ALL_HOSTS)).unwrap();
        assert_eq!(goes_until(stack, at(0), SECOND), []);

        stack.join_group(&one, group(ONE)).unwrap();
        stack.join_group(&one, group(ALL_HOSTS)).unwrap();
        stack.leave_group(&one, group(ALL_HOSTS)).unwrap();
        stack.join_group(&other, group(ONE)).unwrap();
        assert_eq!(goes(stack, at(0)), [(REPORTS, vec![(TO_EXCLUDE, ONE)])]);
        // The first goes before its group's second word did: the other owes it.
        stack.close(one).unwrap();
        let rest = goes_until(stack, at(0), SECOND);
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].1, (REPORTS, vec![(TO_EXCLUDE, ONE)]));
        stack.close(other).unwrap();
        assert_eq!(goes(stack, at(3000)), [(REPORTS, vec![(TO_INCLUDE, ONE)])]);
    });
}

/// RFC 9776, 5.2: one answer, never at once, and the sooner of two.
#[test]
fn a_query_is_answered_within_its_time() {
    run_hearing::<4>(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        // Nobody hears a group: nothing is known of routers.
        assert_eq!(input!(stack, at(0), third(None, 10)), []);
        assert_eq!(stack.poll_deadline(), None);
        for address in [ONE, OTHER] {
            stack.join_group(&socket, group(address)).unwrap();
        }
        goes_until(stack, at(0), SECOND);

        let all = (REPORTS, vec![(IS_EXCLUDE, ONE), (IS_EXCLUDE, OTHER)]);
        for (tenths, whole) in [(100, 10_000), (1, 100), (0, 100)] {
            let now = at(20_000);
            assert_eq!(input!(stack, now, third(None, 100)), []);
            assert_eq!(input!(stack, now, third(None, tenths)), []);
            assert_eq!(goes(stack, now), [], "not at once");
            let answers = goes_until(stack, now, Duration::from_millis(whole));
            assert_eq!(answers.len(), 1, "one for both");
            assert_eq!(answers[0].1, all);
            assert_eq!(stack.poll_deadline(), None);
        }
        // However often it is asked, the answer waits no longer.
        input!(stack, at(30_000), third(None, 100));
        let mut waits = stack.poll_deadline();
        for _ in 0..50 {
            input!(stack, at(30_000), third(None, 100));
            assert!(stack.poll_deadline() <= waits);
            waits = stack.poll_deadline();
        }
        assert_eq!(
            goes_until(stack, at(30_000), Duration::from_secs(10)).len(),
            1
        );
        // One group's is for that group, and of a group that is not heard nothing is said.
        input!(stack, at(40_000), third(Some(OTHER), 10));
        let answers = goes_until(stack, at(40_000), SECOND);
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].1, (REPORTS, vec![(IS_EXCLUDE, OTHER)]));
        input!(stack, at(50_000), third(Some([239, 9, 9, 9]), 10));
        assert_eq!(goes_until(stack, at(50_000), SECOND), []);
    });
}

/// RFC 9776, 7.2.1 and 8.12; RFC 2236, 3.
#[test]
fn a_router_of_version_2_is_told_in_its_words_until_it_is_gone() {
    run_hearing::<4>(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        stack.join_group(&socket, group(ONE)).unwrap();
        stack.join_group(&socket, group(OTHER)).unwrap();
        stack.leave_group(&socket, group(OTHER)).unwrap();
        assert_eq!(goes(stack, at(0)).len(), 1);
        // The second words of the join and of the leave were for a router of version 3.
        input!(stack, at(0), second(10));
        let answers = goes_until(stack, at(0), SECOND);
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].1, (ONE, vec![(REPORT_2, ONE)]));

        stack.join_group(&socket, group(OTHER)).unwrap();
        let joined = goes_until(stack, at(2000), SECOND);
        let word = (OTHER, vec![(REPORT_2, OTHER)]);
        assert_eq!(
            joined.into_iter().map(|(_, said)| said).collect::<Vec<_>>(),
            [word.clone(), word]
        );
        stack.leave_group(&socket, group(ONE)).unwrap();
        let left = goes_until(stack, at(5000), SECOND);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].1, (ALL_ROUTERS, vec![(LEAVE_2, ONE)]));

        // Two times 125 s and ten times one second behind its query it is thought to be gone.
        assert_eq!(stack.poll_deadline(), Some(at(260_000)));
        goes(stack, at(260_000));
        input!(stack, at(260_000), third(None, 10));
        let answers = goes_until(stack, at(260_000), SECOND);
        assert_eq!(answers[0].1, (REPORTS, vec![(IS_EXCLUDE, OTHER)]));
    });
}

/// RFC 9776, 4.1.2, 7.2.1 and 9.1.
#[test]
fn what_is_no_query_for_us_changes_nothing() {
    run_hearing::<4>(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        stack.join_group(&socket, group(ONE)).unwrap();
        goes_until(stack, at(0), SECOND);
        let general = [0x11, 10, 0, 0, 0, 0, 0, 0, 2, 125, 0, 0];
        let refused = |why| [NetEvent::Query(why)];
        let now = at(5000);
        assert_eq!(
            input!(stack, now, query(ALL_HOSTS, &general, &[])),
            refused(QueryDrop::Astray)
        );
        // Another option stands before the routers' end of the list.
        assert_eq!(
            input!(stack, now, query(ALL_HOSTS, &general, &[0, 0x94, 4, 0])),
            refused(QueryDrop::Astray)
        );
        assert_eq!(
            input!(stack, now, query(ONE, &general, &ALERT)),
            refused(QueryDrop::Astray)
        );
        assert_eq!(
            input!(stack, now, second(0)),
            refused(QueryDrop::FirstVersion)
        );
        assert_eq!(
            input!(stack, now, query(ALL_HOSTS, &general[..10], &ALERT)),
            refused(QueryDrop::Malformed)
        );
        let mut damaged = third(None, 10);
        *damaged.last_mut().unwrap() ^= 1;
        assert_eq!(input!(stack, now, damaged), [NetEvent::Checksum]);
        // Another host's report is nobody's question.
        assert_eq!(
            input!(
                stack,
                now,
                query(ONE, &[0x16, 0, 0, 0, 239, 1, 2, 3], &ALERT)
            ),
            []
        );
        assert_eq!(stack.poll_deadline(), None);
        assert_eq!(goes(stack, now), []);
    });
}

/// Another link may be another network's: its routers hear of every group that is heard, twice, and by version 3.
#[test]
fn another_link_hears_of_every_group() {
    run_hearing::<4>(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        stack.join_group(&socket, group(ONE)).unwrap();
        goes_until(stack, at(0), SECOND);
        input!(stack, at(2000), second(10));
        goes_until(stack, at(2000), SECOND);
        stack.port_mut().up = Some(7);
        stack.observe_link(at(5000));
        let all = goes_until(stack, at(5000), SECOND);
        let word = (REPORTS, vec![(TO_EXCLUDE, ONE)]);
        assert_eq!(
            all.into_iter().map(|(_, said)| said).collect::<Vec<_>>(),
            [word.clone(), word]
        );
    });
}

/// The place of a leave that is still told is another join's, where no other is free; and the walk of the work is the
/// chain's at each step.
#[test]
fn a_leave_keeps_no_place_from_a_join() {
    run_hearing::<4>(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        for last in 1..=4 {
            stack.join_group(&socket, group([239, 0, 0, last])).unwrap();
        }
        assert_eq!(goes(stack, at(0))[0].1.len(), 4);
        stack.leave_group(&socket, group([239, 0, 0, 2])).unwrap();
        assert_eq!(stack.demands(at(0), &()).count(), 1);
        stack.join_group(&socket, group([239, 0, 0, 5])).unwrap();
        let (_, records) = goes(stack, at(0)).remove(0);
        assert!(records.contains(&(TO_EXCLUDE, [239, 0, 0, 5])));
        assert!(!records.contains(&(TO_INCLUDE, [239, 0, 0, 2])));
        // A group that is left and joined again tells that it is heard, and no more that it was left.
        stack.leave_group(&socket, group([239, 0, 0, 5])).unwrap();
        stack.join_group(&socket, group([239, 0, 0, 5])).unwrap();
        let (_, records) = goes(stack, at(0)).remove(0);
        assert_eq!(
            records
                .iter()
                .filter(|(_, group)| group[3] == 5)
                .collect::<Vec<_>>(),
            [&(TO_EXCLUDE, [239, 0, 0, 5])]
        );

        // What an application sends goes beside it.
        let block = filled(stack.pool(), b"?");
        let to = Remote {
            address: Ipv4Address::new(ONE),
            port: 7,
        };
        stack.send(at(0), &socket, to, block).unwrap();
        stack.leave_group(&socket, group([239, 0, 0, 1])).unwrap();
        send_next(stack, at(0)).unwrap();
        let (header, packet) = EthernetHeader::parse(&stack.port_mut().sent[0]).unwrap();
        assert_eq!((header.source, packet[9]), (Eui48::new(LOCAL), 2));
    });
}
