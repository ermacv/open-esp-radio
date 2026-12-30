extern crate std;

use oer_protocols_network_wire::tcp::{Control, Header, SequenceNumber, Then};

use super::super::at;
use super::bench::{CELLS, DELAY, OPTIONS, POOL, Permits, SIZE, Seen, WINDOW, bench, remote, text};
use crate::{Dropped, NetEvent, Read, WindowBlocks};

/// SHLD-18 and SHLD-19: one waits, the second does not.
#[test]
fn an_acknowledgement_waits_for_a_second_segment() {
    bench(|b| {
        let id = b.open();
        b.says(&text(0, 1460));
        b.quiet(DELAY - 1);
        let sent = b.pass(1);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1.acknowledges(), b.next);
        b.says(&text(1460, 1460));
        b.none();
        b.says(&text(2920, 1460));
        assert_eq!(b.one().acknowledges(), b.next);
        assert_eq!(b.reads(&id), text(0, 4380));
    });
}

/// Whatever goes carries it.
#[test]
fn a_text_of_ours_carries_the_acknowledgement() {
    bench(|b| {
        let id = b.open();
        b.says(b"question");
        b.gives(&id, b"answer");
        assert_eq!(b.one().acknowledges(), b.next);
        b.acknowledges(6);
        b.quiet(DELAY * 2);
    });
}

/// MUST-58 and MUST-59: all that came is one acknowledgement.
#[test]
fn a_turns_segments_are_acknowledged_once() {
    bench(|b| {
        let id = b.open();
        for at in 0..4 {
            b.says(&text(at * 1460, 1460));
        }
        assert_eq!(b.one().acknowledges(), b.next);
        assert_eq!(b.reads(&id).len(), 4 * 1460);
    });
}

/// RFC 5681, 4.2: past a gap, into it, and what is old, at once.
#[test]
fn a_gap_is_told_at_once_and_filled() {
    bench(|b| {
        let id = b.open();
        let first = b.next;
        let arrives = |b: &mut super::bench::Bench<'_, _>, from: u32, length: usize| {
            let header = Header {
                sequence: SequenceNumber::new(first.wrapping_add(from)),
                ..b.stream(Then::Push)
            };
            b.hears(&header, &text(from as usize, length));
            b.one().acknowledges().wrapping_sub(first)
        };
        assert_eq!(arrives(b, 100, 100), 0);
        assert_eq!(arrives(b, 300, 100), 0);
        assert!(matches!(b.net.read(&id), Ok(Read::Nothing)));
        assert_eq!(arrives(b, 0, 100), 200);
        assert_eq!(arrives(b, 50, 100), 200);
        assert_eq!(b.reads(&id), text(0, 200));
        assert_eq!(arrives(b, 150, 200), 400);
        assert_eq!(b.reads(&id), text(200, 200));
        assert_eq!(b.free(), POOL);
    });
}

/// RFC 2018, 7: what is kept past a gap, the block of what came last first.
/// Its cases, and every later one from the last on.
#[test]
fn what_is_kept_is_told_the_newest_first() {
    /// The segment that comes, by its number, the acknowledgement and the
    /// blocks, in segments.
    type Row = (u32, u32, &'static [(u32, u32)]);
    let cases: [&[Row]; 4] = [
        // Case 1: the last four are lost.
        &[(0, 1, &[]), (1, 2, &[]), (2, 3, &[]), (3, 4, &[])],
        // Case 2: the first is.
        &[
            (1, 0, &[(1, 2)]),
            (2, 0, &[(1, 3)]),
            (3, 0, &[(1, 4)]),
            (0, 4, &[]),
        ],
        // Case 3: every other one is, and two of them come late.
        &[
            (0, 1, &[]),
            (2, 1, &[(2, 3)]),
            (4, 1, &[(4, 5), (2, 3)]),
            (6, 1, &[(6, 7), (2, 3), (4, 5)]),
            (3, 1, &[(2, 5), (6, 7)]),
            (1, 5, &[(6, 7)]),
            (5, 7, &[]),
        ],
        // A fifth island is not kept, and so not told of.
        &[
            (1, 0, &[(1, 2)]),
            (3, 0, &[(3, 4), (1, 2)]),
            (5, 0, &[(5, 6), (1, 2), (3, 4)]),
            (7, 0, &[(7, 8), (1, 2), (3, 4), (5, 6)]),
            (9, 0, &[(7, 8), (1, 2), (3, 4), (5, 6)]),
            // What came again is of the block that has it.
            (3, 0, &[(3, 4), (1, 2), (5, 6), (7, 8)]),
            (4, 0, &[(3, 6), (1, 2), (7, 8)]),
        ],
    ];
    const SEGMENT: u32 = 500;
    for rows in cases {
        bench(|b| {
            b.selective = Permits::Sacks;
            let id = b.open();
            let first = b.next;
            for &(number, acknowledged, kept) in rows {
                b.next = first.wrapping_add(number * SEGMENT);
                b.says(&text((number * SEGMENT) as usize, SEGMENT as usize));
                let told = b.pass(DELAY).remove(0).1;
                let on = told.acknowledges().wrapping_sub(first);
                assert_eq!(on, acknowledged * SEGMENT);
                let blocks: std::vec::Vec<_> = kept
                    .iter()
                    .map(|(from, to)| (from * SEGMENT, to * SEGMENT))
                    .collect();
                assert_eq!(told.keeps(first), blocks, "after {number}");
            }
            let end = b.reads(&id).len();
            assert_eq!(end % SEGMENT as usize, 0);
        });
    }
}

/// The blocks go with every segment while there is a gap, a text's too: its
/// octets give way to them (RFC 9293, 3.7.1), and it waits for no more.
#[test]
fn a_text_beside_blocks_is_shorter_and_does_not_wait() {
    bench(|b| {
        b.selective = Permits::Sacks;
        let id = b.open();
        let first = b.next;
        b.next = first.wrapping_add(100);
        b.says(&text(100, 100));
        b.one();
        b.gives(&id, &text(0, 1000));
        let sent = b.one();
        assert_eq!(sent.text.len(), 1000);
        // Something is under way, and what is given is one segment and more.
        b.gives(&id, &text(1000, SIZE));
        let sent = b.one();
        // One block and its padding are twelve octets.
        assert_eq!(
            (sent.text.len(), sent.keeps(first)),
            (1448, std::vec![(100, 200)])
        );
        b.next = first;
        b.says(&text(0, 100));
        assert_eq!(b.one().keeps(first), []);
    });
}

/// A peer that asked for no blocks is told of none, so a text gives nothing up for them.
#[test]
fn a_text_to_a_peer_without_sack_is_whole_beside_a_gap() {
    bench(|b| {
        let id = b.open();
        let first = b.next;
        b.next = first.wrapping_add(100);
        b.says(&text(100, 100));
        b.one();
        b.gives(&id, &text(0, 1000));
        b.one();
        b.gives(&id, &text(1000, SIZE));
        let sent = b.one();
        assert_eq!((sent.text.len(), sent.keeps(first)), (1460, std::vec![]));
    });
}

/// Three acknowledgements of one number are what a sender without SACK goes
/// on by (RFC 5681, 3.2): however many segments a turn reads past a gap, it
/// has three, and one when the gap is filled.
#[test]
fn a_gap_is_told_three_times_and_no_more() {
    for (segments, copies) in [(1, 1), (2, 2), (3, 3), (4, 3)] {
        bench(|b| {
            let id = b.open();
            let first = b.next;
            b.next = first.wrapping_add(10);
            for at in 1..=segments {
                b.says(&text(at * 10, 10));
            }
            let told: std::vec::Vec<_> = b.all().iter().map(Seen::acknowledges).collect();
            assert_eq!(told, std::vec![first; copies]);
            b.next = first.wrapping_add(200);
            b.says(b"far");
            b.next = first;
            b.says(&text(0, 10));
            let on = first.wrapping_add(10 + u32::try_from(segments * 10).unwrap());
            assert_eq!(b.one().acknowledges(), on);
            assert_eq!(b.reads(&id).len(), 10 + segments * 10);
        });
    }
}

/// A peer that is told what is kept needs no copies: one a turn says it all.
#[test]
fn a_gap_is_told_once_with_its_blocks() {
    bench(|b| {
        b.selective = Permits::Sacks;
        b.open();
        let first = b.next;
        b.next = first.wrapping_add(10);
        for at in 1..=5 {
            b.says(&text(at * 10, 10));
        }
        let told = b.one();
        assert_eq!(told.acknowledges(), first);
        assert_eq!(told.keeps(first), [(10, 60)]);
    });
}

/// A FIN ahead of missing text counts when the text is there, though it
/// does not come again.
#[test]
fn a_fin_counts_when_all_before_it_is_here() {
    bench(|b| {
        let id = b.open();
        let first = b.next;
        let fin = Header {
            sequence: SequenceNumber::new(first.wrapping_add(3)),
            ..b.stream(Then::End)
        };
        b.hears(&fin, b"def");
        assert_eq!(b.one().acknowledges(), first);
        assert!(matches!(b.net.read(&id), Ok(Read::Nothing)));
        b.says(b"abc");
        assert_eq!(b.one().acknowledges(), first.wrapping_add(7));
        assert_eq!(b.reads(&id), b"abcdef");
        assert!(matches!(b.net.read(&id), Ok(Read::Finished)));
        // Again: answered as it was, and text past it is nobody's.
        b.hears(&fin, b"def");
        assert_eq!(b.one().acknowledges(), first.wrapping_add(7));
        b.next = first.wrapping_add(7);
        b.hears(&b.stream(Then::Push), b"more");
        assert_eq!(b.one().acknowledges(), b.next);
        assert_eq!(b.reads(&id), b"");
    });
}

/// The same with the text's end lost and the FIN alone.
#[test]
fn a_fin_alone_waits_for_its_text() {
    bench(|b| {
        let id = b.open();
        b.net.finish(at(b.now), &id);
        b.one();
        b.acknowledges(1);
        let first = b.next;
        b.next = first.wrapping_add(4);
        b.closes();
        assert_eq!(b.one().acknowledges(), first);
        assert_eq!(b.ended(&id), None);
        b.next = first;
        b.says(b"text");
        assert_eq!(b.one().acknowledges(), first.wrapping_add(5));
        assert_eq!(b.ended(&id), Some(crate::Ending::Finished));
        assert_eq!(b.reads(&id), b"text");
    });
}

/// The window closes as the text is not read, and opens by a segment's worth
/// (MUST-39), told at once.
#[test]
fn an_unread_window_closes_and_a_read_opens_it() {
    bench(|b| {
        let id = b.open();
        let mut at = 0;
        while at < WINDOW {
            let length = 1460.min(WINDOW - at);
            b.says(&text(at, length));
            at += length;
        }
        let full = b.one();
        assert_eq!((full.acknowledges(), full.header.window.get()), (b.next, 0));
        // What comes now is not taken, and answered (3.8.6.1).
        b.hears(&b.stream(Then::Push), b"!");
        let still = b.one();
        assert_eq!(
            (still.acknowledges(), still.header.window.get()),
            (b.next, 0)
        );
        let Ok(Read::Text(first)) = b.net.read(&id) else {
            panic!("there is text");
        };
        assert_eq!(first.octets(), text(0, SIZE));
        assert_eq!(usize::from(b.one().header.window.get()), SIZE);
        b.net.pool().give(first.into_block());
        assert_eq!(b.reads(&id), text(SIZE, WINDOW - SIZE));
        assert_eq!(usize::from(b.one().header.window.get()), WINDOW);
        b.says(b"!");
        assert_eq!(b.reads(&id), b"!");
        // An octet of room is not worth a word: its text is acknowledged in
        // its time.
        b.quiet(DELAY - 1);
        assert_eq!(b.pass(1).len(), 1);
    });
}

/// An acknowledgement in a segment that a closed window does not take still
/// counts, and so does a probe's of one octet.
#[test]
fn a_closed_window_hears_acknowledgements() {
    bench(|b| {
        let id = b.open();
        b.gives(&id, b"ours");
        b.all();
        let mut at = 0;
        while at < WINDOW {
            let length = 1460.min(WINDOW - at);
            b.says(&text(at, length));
            at += length;
        }
        b.all();
        b.got = b.got.wrapping_add(4);
        b.hears(&b.stream(Then::Push), b"!");
        assert_eq!(b.acknowledged(&id), 4);
        assert_eq!(b.one().acknowledges(), b.next);
        // A FIN needs room for its number.
        b.hears(&b.stream(Then::End), &[]);
        assert_eq!(b.one().acknowledges(), b.next);
        b.reads(&id);
        b.one();
        b.closes();
        assert_eq!(b.one().acknowledges(), b.next);
    });
}

/// The text fills the window to its last octet, and the FIN behind it is one past it.
fn fills_and_ends(b: &mut super::bench::Bench<'_, impl crate::Brand>) {
    let mut at = 0;
    while at + 1460 < WINDOW {
        b.says(&text(at, 1460));
        at += 1460;
    }
    let last = text(at, WINDOW - at);
    b.hears(&b.stream(Then::End), &last);
    b.next = b.next.wrapping_add(u32::try_from(last.len()).unwrap());
}

/// RFC 9293, 3.10.7.4: what of a segment lies outside the window is cut off. A FIN one past the window is
/// such a part: the text counts and the FIN does not, a segment that comes before our acknowledgement finds the
/// window closed, and the FIN ends the stream once it comes again with room for its number.
#[test]
fn a_fin_one_past_the_window_is_not_taken_and_what_follows_finds_it_closed() {
    bench(|b| {
        let id = b.open();
        fills_and_ends(b);
        // Before our acknowledgement went: text behind the FIN, and the FIN alone.
        let behind = Header {
            sequence: SequenceNumber::new(b.next.wrapping_add(1)),
            ..b.stream(Then::Push)
        };
        b.hears(&behind, b"late");
        b.hears(&b.stream(Then::End), &[]);
        let sent = b.all();
        assert!(!sent.is_empty());
        for told in &sent {
            assert!(!told.is_reset());
            assert_eq!((told.acknowledges(), told.header.window.get()), (b.next, 0));
        }
        assert_eq!(b.ended(&id), None);
        assert_eq!(b.reads(&id), text(0, WINDOW));
        assert!(matches!(b.net.read(&id), Ok(Read::Nothing)), "it goes on");
        b.all();
        b.closes();
        assert_eq!(b.one().acknowledges(), b.next);
        assert!(matches!(b.net.read(&id), Ok(Read::Finished)));
    });
}

/// RFC 5961, 4.2, and RFC 9293, 3.10.7.4: a SYN of a connection that stands is answered by an acknowledgement and
/// changes nothing, wherever its number lies: also at the edge of a window that is full, and one past it.
#[test]
fn a_forged_syn_moves_no_window() {
    bench(|b| {
        let id = b.open();
        fills_and_ends(b);
        b.all();
        for past in [0, 1, u32::MAX, 0x8000_0000] {
            // Past the time in which a second challenge is withheld.
            b.now += 1_000;
            let forged = Header {
                sequence: SequenceNumber::new(b.next.wrapping_add(past)),
                ..b.peers(Control::Synchronize(b.syn_options()))
            };
            b.hears(&forged, &[]);
            let told = b.one();
            assert!(!told.is_reset(), "{past:#x}");
            assert_eq!(
                (told.acknowledges(), told.header.window.get()),
                (b.next, 0),
                "{past:#x}"
            );
            assert_eq!(b.ended(&id), None, "{past:#x}");
        }
        assert_eq!(b.reads(&id), text(0, WINDOW));
        b.all();
        b.says(b"on");
        assert_eq!(b.reads(&id), b"on");
    });
}

/// RFC 9293, 3.10.7.4, Table 6: what does not lie in the window is answered
/// and changes nothing.
#[test]
fn a_segment_outside_the_window_is_answered() {
    bench(|b| {
        let id = b.open();
        b.says(b"abc");
        b.pass(DELAY);
        for sequence in [
            b.next.wrapping_sub(3),
            b.next.wrapping_add(u32::try_from(WINDOW).unwrap()),
        ] {
            let header = Header {
                sequence: SequenceNumber::new(sequence),
                ..b.stream(Then::Push)
            };
            b.hears(&header, b"abc");
            assert_eq!(b.one().acknowledges(), b.next);
        }
        // Half in, half out: the part inside counts.
        let header = Header {
            sequence: SequenceNumber::new(b.next.wrapping_sub(2)),
            ..b.stream(Then::Push)
        };
        b.hears(&header, b"bcdef");
        let sent = b.pass(DELAY);
        assert_eq!(sent[0].1.acknowledges(), b.next.wrapping_add(3));
        assert_eq!(b.reads(&id), b"abcdef");
    });
}

/// MUST-3: a wrong sum is no segment, whatever it says.
#[test]
fn a_wrong_checksum_changes_nothing() {
    bench(|b| {
        let id = b.open();
        b.gives(&id, b"ours");
        b.all();
        b.got = b.got.wrapping_add(4);
        for (header, text) in [
            (b.stream(Then::End), &b"text"[..]),
            (b.stream(Then::More), &b""[..]),
            (
                b.peers(oer_protocols_network_wire::tcp::Control::Reset),
                b"",
            ),
        ] {
            let mut frame = super::bench::frame(&header, text);
            let last = frame.len() - 1;
            frame[last] ^= 1;
            b.events.0.clear();
            b.net.input(at(b.now), &frame, &mut b.events);
            assert_eq!(b.events.0, [NetEvent::Checksum]);
            b.none();
            assert_eq!((b.acknowledged(&id), b.ended(&id)), (0, None));
            assert!(matches!(b.net.read(&id), Ok(Read::Nothing)));
        }
    });
}

/// The pool is empty: the text is lost and told, the peer sends it again,
/// and the window follows what is free.
#[test]
fn without_memory_a_text_is_lost_and_comes_again() {
    bench(|b| {
        let id = b.open();
        let mut taken = std::vec::Vec::new();
        while let Ok(block) = b.net.pool().take() {
            taken.push(block);
        }
        b.events.0.clear();
        let next = b.next;
        b.says(b"text");
        assert_eq!(b.events.0, [NetEvent::TextLost(Dropped::Memory)]);
        assert_eq!(b.one().acknowledges(), next);
        // An acknowledgement needs none.
        b.next = next;
        b.net.pool().give(taken.pop().unwrap());
        b.gives(&id, b"ours");
        b.one();
        b.acknowledges(4);
        assert_eq!(b.acknowledged(&id), 4);
        b.says(b"text");
        assert_eq!(b.reads(&id), b"text");
        for block in taken {
            b.net.pool().give(block);
        }
        assert_eq!(b.free(), POOL);
    });
}

/// A window that could not open for want of blocks opens when they are back,
/// without a word of the peer.
#[test]
fn a_window_opens_when_the_pool_has_blocks_again() {
    bench(|b| {
        let id = b.open();
        let mut at = 0;
        while at < WINDOW {
            let length = 1460.min(WINDOW - at);
            b.says(&text(at, length));
            at += length;
        }
        let mut taken = std::vec::Vec::new();
        while let Ok(block) = b.net.pool().take() {
            taken.push(block);
        }
        let mut read = std::vec::Vec::new();
        while let Ok(Read::Text(text)) = b.net.read(&id) {
            read.push(text);
        }
        assert_eq!(b.one().header.window.get(), 0);
        b.none();
        for block in taken {
            b.net.pool().give(block);
        }
        assert_eq!(usize::from(b.one().header.window.get()), WINDOW);
        assert_eq!(read.len(), CELLS);
    });
}

/// A repeat that carries new text and the end behind the old one: only the
/// new counts, and all of it.
#[test]
fn a_repeat_that_goes_on_to_the_end_counts() {
    bench(|b| {
        let id = b.open();
        b.says(b"abc");
        b.pass(DELAY);
        let again = Header {
            sequence: SequenceNumber::new(b.next.wrapping_sub(3)),
            ..b.stream(Then::End)
        };
        b.hears(&again, b"abcdef");
        assert_eq!(b.one().acknowledges(), b.next.wrapping_add(4));
        assert_eq!(b.reads(&id), b"abcdef");
        assert!(matches!(b.net.read(&id), Ok(Read::Finished)));
    });
}

/// Each connection has its own number of a window's blocks, of the table's:
/// a peer that sends past it finds no memory of ours taken.
#[test]
fn a_connection_has_the_window_its_holder_gave() {
    for (blocks, window) in [(1, SIZE), (2, 2 * SIZE), (CELLS + 1, WINDOW)] {
        bench(|b| {
            let blocks = WindowBlocks::new(blocks).unwrap();
            let id = b.net.connect(at(b.now), remote(), OPTIONS, blocks).unwrap();
            assert_eq!(usize::from(b.syn().header.window.get()), window);
            b.accepts(b.syn_options());
            // It has all it may have, and tells of no more.
            b.quiet(1000);
            for piece in 0..2 * WINDOW / 1024 {
                b.hears(&b.stream(Then::More), &text(piece * 1024, 1024));
                b.next = b.next.wrapping_add(1024);
            }
            b.all();
            assert_eq!(b.free(), POOL - window / SIZE);
            assert_eq!(b.reads(&id), text(0, window));
        });
    }
}

/// The blocks kept for the streams are there when every other is taken: for
/// what comes, and for the copy a reader needs of a cell with a gap in it.
#[test]
fn a_window_that_was_announced_is_memory_that_is_there() {
    bench(|b| {
        b.net.pool().keep(3);
        let two = WindowBlocks::new(2).unwrap();
        let id = b.net.connect(at(b.now), remote(), OPTIONS, two).unwrap();
        b.syn();
        b.accepts(b.syn_options());
        let mut others = std::vec::Vec::new();
        while let Ok(block) = b.net.pool().take() {
            others.push(block);
        }
        assert_eq!(b.free(), 3);
        // A gap in the first cell, and the second cell full.
        b.says(&text(0, 100));
        b.next = b.next.wrapping_add(100);
        let rest = text(200, 2 * SIZE - 200);
        for piece in rest.chunks(1000) {
            b.hears(&b.stream(Then::More), piece);
            b.next = b.next.wrapping_add(u32::try_from(piece.len()).unwrap());
        }
        b.all();
        assert_eq!(b.free(), 1);
        let Read::Text(first) = b.net.read(&id).unwrap() else {
            panic!("a text before the gap");
        };
        assert_eq!((first.octets(), b.free()), (&text(0, 100)[..], 0));
        b.net.pool().give(first.into_block());
        for block in others {
            b.net.pool().give(block);
        }
    });
}
