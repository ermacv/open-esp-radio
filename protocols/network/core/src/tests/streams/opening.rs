extern crate std;

use std::vec::Vec;

use oer_protocols_network_wire::tcp::{
    Control, Header, SegmentSize, SequenceNumber, SynOptions, Then, WindowScale,
};

use super::super::{OUR_IP, at};
use super::bench::{Brand, IRS, OPTIONS, PATIENCE, Permits, WHOLE, WINDOW, bench, remote, text};
use crate::{
    ConnectRefused, ConnectionOptions, Ending, ListenOptions, Progress, Remote, WriteRefusal,
};
use oer_protocols_network_wire::address::Ipv4Address;

#[test]
fn a_syn_says_what_we_take() {
    bench(|b| {
        let id = b.connects();
        assert_eq!(b.net.progress(&id), Ok(Progress::Opening));
        let syn = b.syn();
        assert_eq!(syn.header.acknowledgement, None);
        assert_eq!(syn.header.ports.destination, 80);
        assert!(syn.header.ports.source >= 1024);
        assert_eq!(usize::from(syn.header.window.get()), WINDOW);
        assert_eq!(
            syn.header.control,
            Control::Synchronize(SynOptions {
                segment: Some(SegmentSize::new(1460)),
                scale: Some(WindowScale::NONE),
                sack: true,
            })
        );
        b.none();
    });
}

#[test]
fn an_accepted_syn_is_acknowledged_at_once() {
    bench(|b| {
        let id = b.open();
        assert!(matches!(
            b.net.progress(&id),
            Ok(Progress::Open {
                acknowledged: 0,
                ..
            })
        ));
        b.quiet(PATIENCE * 3);
        assert_eq!(b.ended(&id), None, "a connection at rest lasts");
    });
}

/// RFC 9293, 3.10.7.3: a RST counts if it acknowledges the SYN, whatever its
/// own number.
#[test]
fn a_refusal_ends_the_opening_and_only_a_true_one() {
    bench(|b| {
        let id = b.connects();
        b.syn();
        let reset = b.peers(Control::Reset);
        for acknowledgement in [None, Some(b.iss), Some(b.iss.wrapping_add(2))] {
            let false_one = Header {
                acknowledgement: acknowledgement.map(SequenceNumber::new),
                ..reset
            };
            b.hears(&false_one, &[]);
            b.none();
            assert_eq!(b.ended(&id), None);
        }
        b.hears(&reset, &[]);
        assert_eq!(b.ended(&id), Some(Ending::Refused));
        b.none();
        let end = b.net.take_end(id).unwrap();
        assert_eq!((end.ending, end.acknowledged), (Ending::Refused, 0));
    });
}

/// An acknowledgement of what we never sent is an old connection's: its
/// holder is told, and our opening goes on (RFC 9293, 3.5.1, Figure 9).
#[test]
fn a_wrong_acknowledgement_is_reset_and_the_opening_goes_on() {
    bench(|b| {
        let id = b.connects();
        b.syn();
        let right = b.got;
        for wrong in [b.iss, right.wrapping_add(1), right.wrapping_sub(9)] {
            for header in [
                b.stream(Then::More),
                b.peers(Control::Synchronize(SynOptions::default())),
            ] {
                let header = Header {
                    acknowledgement: Some(SequenceNumber::new(wrong)),
                    ..header
                };
                b.hears(&header, &[]);
                let reset = b.one();
                assert!(reset.is_reset());
                assert_eq!(reset.sequence(), wrong);
                assert_eq!(reset.header.acknowledgement, None);
            }
        }
        // The right number without a SYN: the SYN,ACK may still be under way.
        b.hears(&b.stream(Then::More), &[]);
        b.none();
        b.accepts(b.syn_options());
        assert_eq!(b.ended(&id), None);
    });
}

/// RFC 6298, 5.5 and 5.7, and RFC 9293, 3.8.3 (MUST-23).
#[test]
fn a_syn_repeats_doubled_for_three_minutes() {
    bench(|b| {
        let id = b.connects();
        let first = b.syn();
        let again = b.pass(200_000);
        let times: Vec<_> = again.iter().map(|(at, _)| *at).collect();
        assert_eq!(times, [1000, 3000, 7000, 15_000, 31_000, 63_000, 123_000]);
        assert!(again.iter().all(|(_, syn)| *syn == first));
        assert_eq!(b.ended(&id), Some(Ending::TimedOut));
    });
}

/// After a lost SYN the first window is one segment (RFC 5681, 3.1) and the
/// first timeout three seconds (RFC 6298, 5.7).
#[test]
fn after_a_lost_syn_the_stream_begins_small() {
    bench(|b| {
        let id = b.connects();
        b.syn();
        assert_eq!(b.pass(1000).len(), 1);
        b.accepts(b.syn_options());
        b.gives(&id, &text(0, 1500));
        b.gives(&id, &text(1500, 1500));
        assert_eq!(b.one().text, text(0, 1460));
        b.quiet(2999);
        assert_eq!(b.pass(1).len(), 1);
    });
}

/// MUST-10: both open at once.
#[test]
fn two_opens_that_cross_are_one_connection() {
    bench(|b| {
        let id = b.connects();
        b.syn();
        let theirs = Header {
            acknowledgement: None,
            ..b.peers(Control::Synchronize(b.syn_options()))
        };
        b.hears(&theirs, &[]);
        let both = b.one();
        assert_eq!(both.sequence(), b.iss);
        assert_eq!(both.acknowledges(), IRS.wrapping_add(1));
        assert!(matches!(both.header.control, Control::Synchronize(_)));
        // Theirs again: ours was lost.
        b.hears(&theirs, &[]);
        assert_eq!(b.one(), both);
        // Another SYN is another connection's.
        b.hears(
            &Header {
                sequence: SequenceNumber::new(77),
                ..theirs
            },
            &[],
        );
        b.none();
        assert_eq!(b.net.progress(&id), Ok(Progress::Opening));
        b.next = b.next.wrapping_add(1);
        b.says(b"hello");
        assert_eq!(b.reads(&id), b"hello");
        // The peer has all our SYN,ACK told: only its text is acknowledged.
        assert_eq!(b.pass(40)[0].1.acknowledges(), b.next);
    });
}

/// The same, ended by the peer's own SYN,ACK, and by a RST.
#[test]
fn a_crossing_open_ends_either_way() {
    bench(|b| {
        let id = b.connects();
        b.syn();
        let theirs = b.peers(Control::Synchronize(b.syn_options()));
        b.hears(
            &Header {
                acknowledgement: None,
                ..theirs
            },
            &[],
        );
        b.one();
        b.accepts(b.syn_options());
        b.gives(&id, b"on");
        assert_eq!(b.one().text, b"on");
    });
    bench(|b| {
        let id = b.connects();
        b.syn();
        let theirs = Header {
            acknowledgement: None,
            ..b.peers(Control::Synchronize(b.syn_options()))
        };
        b.hears(&theirs, &[]);
        b.one();
        b.hears(&b.peers(Control::Reset), &[]);
        assert_eq!(b.ended(&id), None, "its number is not the next one");
        b.next = b.next.wrapping_add(1);
        b.hears(&b.peers(Control::Reset), &[]);
        assert_eq!(b.ended(&id), Some(Ending::Refused));
    });
}

/// MUST-15 and MUST-16; none said, zero and a tiny one.
#[test]
fn our_segments_are_what_the_peer_takes() {
    for (said, sent) in [
        (None, 536),
        (Some(0), 536),
        (Some(1), 48),
        (Some(48), 48),
        (Some(600), 600),
        (Some(1460), 1460),
        (Some(9000), 1460),
    ] {
        bench(|b| {
            let id = b.connects();
            b.syn();
            b.accepts(SynOptions {
                segment: said.map(SegmentSize::new),
                ..b.syn_options()
            });
            b.gives(&id, &text(0, 1500));
            assert_eq!(b.all()[0].text.len(), sent, "{said:?}");
        });
    }
}

/// RFC 7323, 2.3: windows are scaled if both SYNs say so, and a SYN's never.
#[test]
fn the_peers_window_is_scaled_only_by_agreement() {
    for (scale, octets) in [(None, 100), (Some(WindowScale::of_option(3)), 800)] {
        bench(|b| {
            let id = b.connects_with(ConnectionOptions {
                coalesce: crate::Coalesce::Never,
                ..OPTIONS
            });
            b.syn();
            b.window = 100;
            b.accepts(SynOptions {
                scale,
                ..b.syn_options()
            });
            b.gives(&id, &text(0, 1500));
            assert_eq!(b.one().text.len(), 100, "a SYN's window is as it is");
            b.acknowledges(100);
            assert_eq!(b.one().text.len(), octets);
        });
    }
}

#[test]
fn an_opening_takes_no_text() {
    bench(|b| {
        let id = b.connects();
        b.syn();
        let mut block = b.net.pool().take().unwrap();
        block.fill(b"early").unwrap();
        let refused = b.net.write(at(b.now), &id, block).unwrap_err();
        assert_eq!(refused.reason, WriteRefusal::Opening);
        assert_eq!(refused.block.octets(), b"early");
        b.net.pool().give(refused.block);
        // Nor the peer's: what lies beside its SYN comes again.
        b.hears(&b.peers(Control::Synchronize(b.syn_options())), b"early");
        assert_eq!(b.one().acknowledges(), IRS.wrapping_add(1));
        assert_eq!(b.reads(&id), b"");
    });
}

/// RFC 9293, 3.10.4 and 3.10.5: nobody is told of an opening that is given
/// up.
#[test]
fn an_opening_is_given_up_in_silence() {
    bench(|b| {
        let id = b.connects();
        b.syn();
        b.net.finish(at(b.now), &id).unwrap();
        assert_eq!(b.ended(&id), Some(Ending::Aborted));
        assert!(b.net.take_end(id).is_ok());
        let id = b.connects();
        b.syn();
        assert_eq!(
            b.net.abort(at(b.now), id, &mut ()).unwrap().ending,
            Ending::Aborted
        );
        b.quiet(5000);
    });
}

#[test]
fn a_connection_is_refused_before_anything_moves() {
    bench(|b| {
        let to = |address: [u8; 4], port| Remote {
            address: Ipv4Address::new(address),
            port,
        };
        for (remote, refused) in [
            (to([192, 0, 2, 255], 80), ConnectRefused::NotAHost),
            (to([255; 4], 80), ConnectRefused::NotAHost),
            (to([224, 0, 0, 1], 80), ConnectRefused::NotAHost),
            (to([0; 4], 80), ConnectRefused::NotAHost),
            (to(OUR_IP, 80), ConnectRefused::NotAHost),
            (to([192, 0, 2, 2], 0), ConnectRefused::NotAHost),
            (to([198, 51, 100, 1], 80), ConnectRefused::NoRoute),
        ] {
            assert_eq!(b.net.connect(at(0), remote, OPTIONS, WHOLE), Err(refused));
        }
        let first = b.connects();
        let _second = b.connects();
        assert_eq!(
            b.net.connect(at(0), remote(), OPTIONS, WHOLE),
            Err(ConnectRefused::NoPlace)
        );
        b.net.abort(at(0), first, &mut ()).unwrap();
        b.connects();
        b.none_but_syns();
    });
}

impl<B: core::fmt::Debug> super::bench::Bench<'_, B> {
    fn none_but_syns(&mut self) {
        assert!(
            self.all()
                .iter()
                .all(|seen| matches!(seen.header.control, Control::Synchronize(_)))
        );
    }
}

/// Each open has a port of its own, though one ended just before.
#[test]
fn no_two_opens_have_one_pair() {
    bench(|b: &mut super::bench::Bench<'_, Brand<'_>>| {
        let mut ports = Vec::new();
        for _ in 0..50 {
            let id = b.connects();
            ports.push(b.syn().header.ports.source);
            b.net.abort(at(0), id, &mut ()).unwrap();
        }
        ports.sort_unstable();
        ports.dedup();
        assert_eq!(ports.len(), 50);
    });
}

/// Whoever answers a SYN that did not go answers another's: what a guess of
/// our numbers would do before the port had room.
#[test]
fn an_answer_to_a_syn_that_did_not_go_is_refused() {
    let mut known = (0, 0);
    bench(|b| {
        b.connects();
        b.syn();
        known = (b.port, b.iss);
    });
    bench(|b| {
        let id = b.connects();
        (b.port, b.iss) = known;
        b.got = b.iss.wrapping_add(1);
        b.hears(&b.peers(Control::Synchronize(b.syn_options())), &[]);
        assert_eq!(b.net.progress(&id), Ok(Progress::Opening));
        assert!(b.all()[0].is_reset());
    });
}

/// RFC 5961, 3.2 holds before the handshake's end too: a RST elsewhere in the
/// window we offered is a guess, and its sender is told where we stand.
#[test]
fn a_guessed_reset_of_a_crossing_open_is_challenged() {
    bench(|b| {
        let id = b.connects();
        b.syn();
        let theirs = Header {
            acknowledgement: None,
            ..b.peers(Control::Synchronize(b.syn_options()))
        };
        b.hears(&theirs, &[]);
        b.one();
        let expects = b.next.wrapping_add(1);
        let reset = |b: &super::bench::Bench<'_, _>, past: u32| Header {
            sequence: SequenceNumber::new(expects.wrapping_add(past)),
            ..b.peers(Control::Reset)
        };
        let window = u32::try_from(WINDOW).unwrap();
        for (past, answers) in [(1, 1), (1, 0), (window, 0)] {
            b.hears(&reset(b, past), &[]);
            let told = b.all();
            assert_eq!(told.len(), answers, "{past}");
            for told in told {
                assert_eq!((told.sequence(), told.acknowledges()), (b.got, expects));
                assert_eq!(told.then(), Then::More);
            }
        }
        b.quiet(500);
        b.hears(&reset(b, window - 1), &[]);
        assert!(!b.one().is_reset());
        b.hears(&reset(b, window), &[]);
        b.none();
        assert_eq!(b.net.progress(&id), Ok(Progress::Opening));
    });
}

/// RFC 2018, 2: a SYN,ACK permits selective acknowledgements to who permitted
/// them, and what a peer that did not is told has none of them.
#[test]
fn selective_acknowledgements_are_for_who_permits_them() {
    for permits in [Permits::Sacks, Permits::None] {
        for opens in [Opens::We, Opens::They] {
            bench(|b| {
                b.selective = permits;
                if opens == Opens::We {
                    b.open();
                } else {
                    b.net.listen(LOCAL_PORT, LISTENS).unwrap();
                    b.port = LOCAL_PORT;
                    let syn = Header {
                        acknowledgement: None,
                        ..b.peers(Control::Synchronize(b.syn_options()))
                    };
                    b.hears(&syn, &[]);
                    let answer = b.one();
                    let Control::Synchronize(options) = answer.header.control else {
                        panic!("{answer:?}");
                    };
                    assert_eq!(options.sack, permits == Permits::Sacks);
                    b.next = b.next.wrapping_add(1);
                    b.got = answer.sequence().wrapping_add(1);
                    b.hears(&b.stream(Then::More), &[]);
                }
                let first = b.next;
                b.next = first.wrapping_add(100);
                b.says(&text(100, 50));
                let told = b.one();
                assert_eq!(told.acknowledges(), first);
                let kept: &[_] = if permits == Permits::Sacks {
                    &[(100, 150)]
                } else {
                    &[]
                };
                assert_eq!(told.keeps(first), kept);
            });
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Opens {
    We,
    They,
}

const LOCAL_PORT: u16 = 8080;
const LISTENS: ListenOptions = ListenOptions {
    window: WHOLE,
    waiting: 1,
    connection: OPTIONS,
};
