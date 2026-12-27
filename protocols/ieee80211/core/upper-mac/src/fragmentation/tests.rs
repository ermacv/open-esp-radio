extern crate std;
use super::*;
use std::vec::Vec;

const WITHIN: Duration = Duration::from_millis(100);
const A: Eui48 = Eui48::new([2, 0, 0, 0, 0, 0xa]);
const B: Eui48 = Eui48::new([2, 0, 0, 0, 0, 0xb]);
const C: Eui48 = Eui48::new([2, 0, 0, 0, 0, 0xc]);
const TO: Eui48 = Eui48::new([2, 0, 0, 0, 0, 1]);
const FROM: Eui48 = Eui48::new([2, 0, 0, 0, 0, 2]);

fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

/// An MSDU of the IPv4 EtherType and `payload`.
fn msdu(payload: &[u8]) -> Vec<u8> {
    let mut bytes = std::vec![0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x00];
    bytes.extend_from_slice(payload);
    bytes
}

/// Fragment `fragment` of MSDU `msdu` from `transmitter`, its packet number
/// 10 and its own number more.
fn part(transmitter: Eui48, msdu: u16, fragment: u8, part: &[u8]) -> Fragment<'_> {
    Fragment {
        lane: Lane {
            receiver: TO,
            transmitter,
            tid: Some(Tid::constant::<0>()),
        },
        destination: TO,
        source: FROM,
        sequence: SequenceControl::from_bytes(((msdu << 4) | u16::from(fragment)).to_le_bytes()),
        more: MoreFragments::Follow,
        number: CcmpPacketNumber::new(10 + u64::from(fragment)),
        part,
    }
}

fn last(fragment: Fragment<'_>) -> Fragment<'_> {
    Fragment {
        more: MoreFragments::Last,
        ..fragment
    }
}

/// The payload of a whole MSDU, its Ethernet front checked, its context
/// freed.
fn read<'m>(fragments: &mut Fragments<'m>, joined: Joined<'m>) -> Vec<u8> {
    let Joined::Whole(whole) = joined else {
        panic!("the MSDU is whole");
    };
    let msdu = whole.msdu();
    assert_eq!(msdu.ether_type, EtherType::new(0x0800));
    assert_eq!((msdu.destination, msdu.source), (TO, FROM));
    let payload = msdu.payload.to_vec();
    fragments.free(whole);
    payload
}

/// An MSDU cut anywhere, into any number of parts, the header of its MSDU
/// among them, is the Ethernet frame it would be whole.
#[test]
fn an_msdu_is_whole_from_its_fragments_wherever_it_was_cut() {
    let payload: Vec<u8> = (0..40).collect();
    let whole = msdu(&payload);
    for size in [1, 3, 7, 8, 9, 20, 47] {
        if whole.len().div_ceil(size) > 16 {
            continue;
        }
        let mut memory = [const { FragmentContext::new() }; LEAST_CONTEXTS];
        let mut fragments = Fragments::new(&mut memory, WITHIN);
        let parts: Vec<&[u8]> = whole.chunks(size).collect();
        for (number, bytes) in parts.iter().enumerate() {
            let fragment = part(A, 7, u8::try_from(number).unwrap(), bytes);
            if number + 1 < parts.len() {
                assert_eq!(fragments.join(&fragment, at(1)), Ok(Joined::Begun));
            } else {
                let joined = fragments.join(&last(fragment), at(1)).unwrap();
                assert_eq!(read(&mut fragments, joined), payload, "parts of {size}");
            }
        }
    }
}

/// Every way in which a second fragment is not the next of the first: it is
/// refused, and the rest of its MSDU then goes on with nothing.
#[test]
fn a_fragment_that_does_not_follow_ends_its_msdu() {
    let whole = msdu(&[1, 2, 3, 4]);
    let (head, tail) = whole.split_at(9);
    let good = part(A, 7, 1, tail);
    let wrong = [
        // CVE-2020-26146: packet numbers that do not follow, up or down.
        Fragment {
            number: CcmpPacketNumber::new(12),
            ..good
        },
        Fragment {
            number: CcmpPacketNumber::new(10),
            ..good
        },
        // CVE-2020-26147: one protected, one not.
        Fragment {
            number: None,
            ..good
        },
        part(A, 8, 1, tail),
        part(A, 7, 2, tail),
        Fragment { source: TO, ..good },
        Fragment {
            destination: FROM,
            ..good
        },
    ];
    for fragment in wrong {
        let mut memory = [const { FragmentContext::new() }; LEAST_CONTEXTS];
        let mut fragments = Fragments::new(&mut memory, WITHIN);
        assert_eq!(
            fragments.join(&part(A, 7, 0, head), at(1)),
            Ok(Joined::Begun)
        );
        assert_eq!(
            fragments.join(&last(fragment), at(1)),
            Err(FragmentRefused::DoesNotFollow),
            "{fragment:?}"
        );
        assert_eq!(
            fragments.join(&last(good), at(1)),
            Err(FragmentRefused::Orphan)
        );
    }
    // The other way round: the first open, the second protected.
    let mut memory = [const { FragmentContext::new() }; LEAST_CONTEXTS];
    let mut fragments = Fragments::new(&mut memory, WITHIN);
    let open = Fragment {
        number: None,
        ..part(A, 7, 0, head)
    };
    assert_eq!(fragments.join(&open, at(1)), Ok(Joined::Begun));
    assert_eq!(
        fragments.join(&last(good), at(1)),
        Err(FragmentRefused::DoesNotFollow)
    );
}

/// A part the air lost is missed by its own number alone where nothing is
/// protected: what came after it ends the MSDU, and no shorter one is made.
#[test]
fn an_open_msdu_with_a_part_missing_is_nothing() {
    let whole = msdu(&[1, 2, 3, 4]);
    let open = |fragment: Fragment<'static>| Fragment {
        number: None,
        ..fragment
    };
    let bytes: &'static [u8] = std::boxed::Box::leak(whole.into_boxed_slice());
    let mut memory = [const { FragmentContext::new() }; LEAST_CONTEXTS];
    let mut fragments = Fragments::new(&mut memory, WITHIN);
    assert_eq!(
        fragments.join(&open(part(A, 7, 0, &bytes[..9])), at(1)),
        Ok(Joined::Begun)
    );
    assert_eq!(
        fragments.join(&last(open(part(A, 7, 2, &bytes[10..]))), at(1)),
        Err(FragmentRefused::DoesNotFollow)
    );
}

/// Another transmitter's fragment, or another TID's, goes on with nothing of
/// this lane, and leaves it as it is.
#[test]
fn lanes_are_put_together_side_by_side() {
    let (one, two) = (msdu(&[1; 6]), msdu(&[2; 6]));
    let mut memory = [const { FragmentContext::new() }; LEAST_CONTEXTS];
    let mut fragments = Fragments::new(&mut memory, WITHIN);
    let of_tid = |fragment: Fragment<'static>, tid| Fragment {
        lane: Lane {
            tid,
            ..fragment.lane
        },
        ..fragment
    };
    let two_tail: &'static [u8] = std::boxed::Box::leak(two[5..].to_vec().into_boxed_slice());
    assert_eq!(
        fragments.join(&part(A, 7, 0, &one[..5]), at(1)),
        Ok(Joined::Begun)
    );
    assert_eq!(
        fragments.join(&last(part(B, 7, 1, &two[5..])), at(1)),
        Err(FragmentRefused::Orphan)
    );
    for tid in [None, Some(Tid::constant::<1>())] {
        assert_eq!(
            fragments.join(&last(of_tid(part(A, 7, 1, two_tail), tid)), at(1)),
            Err(FragmentRefused::Orphan)
        );
    }
    assert_eq!(
        fragments.join(&part(B, 7, 0, &two[..5]), at(1)),
        Ok(Joined::Begun)
    );
    let first = fragments
        .join(&last(part(A, 7, 1, &one[5..])), at(1))
        .unwrap();
    let second = fragments
        .join(&last(part(B, 7, 1, &two[5..])), at(1))
        .unwrap();
    assert_eq!(read(&mut fragments, first), [1; 6]);
    assert_eq!(read(&mut fragments, second), [2; 6]);
}

/// A new MSDU of a lane ends the one before; with no free context it takes
/// the one that began first, and never one whose reader has not come.
#[test]
fn a_new_msdu_takes_its_lanes_context_then_a_free_one_then_the_oldest() {
    let whole = msdu(&[5; 4]);
    let (head, tail) = whole.split_at(4);
    let d = Eui48::new([2, 0, 0, 0, 0, 0xd]);
    let mut memory = [const { FragmentContext::new() }; LEAST_CONTEXTS];
    let mut fragments = Fragments::new(&mut memory, WITHIN);
    assert_eq!(
        fragments.join(&part(A, 7, 0, head), at(1)),
        Ok(Joined::Begun)
    );
    // The lane's own, though one is free.
    assert_eq!(
        fragments.join(&part(A, 8, 0, head), at(2)),
        Ok(Joined::Begun)
    );
    assert_eq!(
        fragments.join(&part(B, 1, 0, head), at(3)),
        Ok(Joined::Begun)
    );
    assert_eq!(
        fragments.join(&part(d, 4, 0, head), at(3)),
        Ok(Joined::Begun)
    );
    let joined = fragments.join(&last(part(A, 8, 1, tail)), at(4)).unwrap();
    assert_eq!(read(&mut fragments, joined), [5; 4]);
    assert_eq!(
        fragments.join(&part(A, 9, 0, head), at(5)),
        Ok(Joined::Begun)
    );
    // All taken: the oldest, B's, gives way.
    assert_eq!(
        fragments.join(&part(C, 3, 0, head), at(6)),
        Ok(Joined::Begun)
    );
    assert_eq!(
        fragments.join(&last(part(B, 1, 1, tail)), at(7)),
        Err(FragmentRefused::Orphan)
    );
    // All whole and unread: there is no context.
    let unread = [
        fragments.join(&last(part(d, 4, 1, tail)), at(8)).unwrap(),
        fragments.join(&last(part(A, 9, 1, tail)), at(8)).unwrap(),
        fragments.join(&last(part(C, 3, 1, tail)), at(8)).unwrap(),
    ];
    assert_eq!(
        fragments.join(&part(B, 2, 0, head), at(9)),
        Err(FragmentRefused::NoContext)
    );
    for joined in unread {
        assert_eq!(read(&mut fragments, joined), [5; 4]);
    }
    assert_eq!(
        fragments.join(&part(B, 2, 0, head), at(9)),
        Ok(Joined::Begun)
    );
}

/// An MSDU has its time from its first fragment.
#[test]
fn a_late_fragment_goes_on_with_nothing() {
    let whole = msdu(&[5; 4]);
    let (head, tail) = whole.split_at(4);
    for (after, expected) in [(WITHIN.as_micros() - 1, true), (WITHIN.as_micros(), false)] {
        let mut memory = [const { FragmentContext::new() }; LEAST_CONTEXTS];
        let mut fragments = Fragments::new(&mut memory, WITHIN);
        assert_eq!(
            fragments.join(&part(A, 7, 0, head), at(5)),
            Ok(Joined::Begun)
        );
        let joined = fragments.join(&last(part(A, 7, 1, tail)), at(5 + after));
        assert_eq!(joined.is_ok(), expected);
    }
}

/// CVE-2020-24586 and CVE-2020-24587: what was begun before a link's end or a
/// key's write goes on with nothing after it; another peer's stays.
#[test]
fn what_is_forgotten_goes_on_with_nothing() {
    let whole = msdu(&[5; 4]);
    let (head, tail) = whole.split_at(4);
    let mut memory = [const { FragmentContext::new() }; LEAST_CONTEXTS];
    let mut fragments = Fragments::new(&mut memory, WITHIN);
    for transmitter in [A, B] {
        assert_eq!(
            fragments.join(&part(transmitter, 7, 0, head), at(1)),
            Ok(Joined::Begun)
        );
    }
    fragments.forget(TO, A);
    assert_eq!(
        fragments.join(&last(part(A, 7, 1, tail)), at(1)),
        Err(FragmentRefused::Orphan)
    );
    let joined = fragments.join(&last(part(B, 7, 1, tail)), at(1)).unwrap();
    assert_eq!(read(&mut fragments, joined), [5; 4]);
}

/// One device may be our access point and our client: what it sends to one of our two
/// addresses is put together beside what it sends to the other, and forgotten without it.
#[test]
fn what_one_device_sends_to_two_of_our_addresses_are_two_lanes() {
    let whole = msdu(&[5; 4]);
    let (head, tail) = whole.split_at(4);
    let mut memory = [const { FragmentContext::new() }; LEAST_CONTEXTS];
    let mut fragments = Fragments::new(&mut memory, WITHIN);
    let to = |receiver, fragment: Fragment<'static>| Fragment {
        lane: Lane {
            receiver,
            ..fragment.lane
        },
        ..fragment
    };
    let head: &'static [u8] = std::boxed::Box::leak(head.to_vec().into_boxed_slice());
    let tail: &'static [u8] = std::boxed::Box::leak(tail.to_vec().into_boxed_slice());
    for receiver in [TO, FROM] {
        assert_eq!(
            fragments.join(&to(receiver, part(A, 7, 0, head)), at(1)),
            Ok(Joined::Begun)
        );
    }
    fragments.forget(TO, A);
    let last = |receiver| last(to(receiver, part(A, 7, 1, tail)));
    assert_eq!(
        fragments.join(&last(TO), at(1)),
        Err(FragmentRefused::Orphan)
    );
    let joined = fragments.join(&last(FROM), at(1)).unwrap();
    assert_eq!(read(&mut fragments, joined), [5; 4]);
}

/// A whole MSDU is its reader's, whatever becomes of its transmitter: its
/// context is not given to the next one while its name is out.
#[test]
fn what_is_whole_stays_its_readers() {
    let mut memory = [const { FragmentContext::new() }; LEAST_CONTEXTS];
    let mut fragments = Fragments::new(&mut memory, WITHIN);
    let whole = msdu(&[5; 4]);
    let joined = [7, 8, 9].map(|number| {
        let joined = fragments.join(&last(part(A, number, 0, &whole)), at(1));
        joined.unwrap()
    });
    fragments.forget(TO, A);
    assert_eq!(
        fragments.join(&part(B, 1, 0, &msdu(&[6; 4])), at(1)),
        Err(FragmentRefused::NoContext)
    );
    for joined in joined {
        assert_eq!(read(&mut fragments, joined), [5; 4]);
    }
}

/// Three whole MSDUs are out at once, each its own context: each is read as it was
/// sent, and given back in another order they leave every context to the next.
#[test]
fn whole_msdus_given_back_in_any_order_leave_every_context() {
    let mut memory = [const { FragmentContext::new() }; LEAST_CONTEXTS];
    let mut fragments = Fragments::new(&mut memory, WITHIN);
    for round in 0..2 {
        let [first, second, third] = [(A, 5), (B, 6), (C, 8)].map(|(from, octet)| {
            let bytes = msdu(&[octet; 4]);
            let joined = fragments.join(&last(part(from, round, 0, &bytes)), at(1));
            let Ok(Joined::Whole(whole)) = joined else {
                panic!("a context is free");
            };
            whole
        });
        assert_ne!(first.number(), second.number());
        assert_ne!(second.number(), third.number());
        assert_ne!(first.number(), third.number());
        assert_eq!(
            (first.lane().transmitter, second.lane().transmitter),
            (A, B)
        );
        assert_eq!(
            fragments.join(&part(A, 9, 0, &msdu(&[7])), at(1)),
            Err(FragmentRefused::NoContext)
        );
        assert_eq!(first.msdu().payload, [5; 4]);
        assert_eq!(second.msdu().payload, [6; 4]);
        assert_eq!(third.msdu().payload, [8; 4]);
        fragments.free(second);
        fragments.free(third);
        fragments.free(first);
    }
}

/// Fragments of one lane, each when it comes.
type Sent<'a> = Vec<(Fragment<'a>, Instant)>;

/// A refused fragment gives its context back: as many of each kind of refusal as
/// there are contexts, which anybody may send, and an MSDU is still put together in
/// each of them.
#[test]
fn refused_fragments_leave_every_context() {
    const N: usize = LEAST_CONTEXTS;
    let long = [1; 1500];
    let head = msdu(&[7; 4]);
    let first = part(A, 1, 0, &head);
    // What a lane sends, and why its last fragment is refused.
    let refused: [(&str, Sent<'_>, FragmentRefused); 6] = [
        (
            "its first is too long",
            std::vec![(part(A, 1, 0, &[1; 1600]), at(1))],
            FragmentRefused::TooLong,
        ),
        (
            "it grows too long",
            std::vec![(first, at(1)), (part(A, 1, 1, &long), at(1))],
            FragmentRefused::TooLong,
        ),
        (
            "it is no MSDU",
            std::vec![(last(part(A, 1, 0, &[0; 20])), at(1))],
            FragmentRefused::NoEtherType,
        ),
        (
            "one is missing",
            std::vec![(first, at(1)), (part(A, 1, 2, &[1]), at(1))],
            FragmentRefused::DoesNotFollow,
        ),
        (
            "it comes too late",
            std::vec![
                (first, at(1)),
                (part(A, 1, 1, &[1]), at(1).saturating_add(WITHIN)),
            ],
            FragmentRefused::Orphan,
        ),
        (
            "nothing began",
            std::vec![(part(A, 1, 1, &[1]), at(1))],
            FragmentRefused::Orphan,
        ),
    ];
    let mut memory = [const { FragmentContext::new() }; N];
    let mut fragments = Fragments::new(&mut memory, WITHIN);
    for (kind, sent, reason) in refused {
        for _ in 0..=N {
            let (end, begun) = sent.split_last().unwrap();
            for (fragment, now) in begun {
                assert_eq!(fragments.join(fragment, *now), Ok(Joined::Begun), "{kind}");
            }
            assert_eq!(fragments.join(&end.0, end.1), Err(reason), "{kind}");
        }
        let whole: Vec<_> = [A, B, C]
            .into_iter()
            .map(|from| fragments.join(&last(part(from, 2, 0, &head)), at(1)))
            .collect();
        assert_eq!(whole.len(), N);
        for joined in whole {
            let joined = joined.unwrap_or_else(|_| panic!("{kind}: a context is out"));
            assert_eq!(read(&mut fragments, joined), [7; 4], "{kind}");
        }
    }
}

/// The longest MSDU is taken, one octet more is not, and neither is one that
/// begins with no RFC 1042 header or ends inside it.
#[test]
fn an_msdu_is_an_ethernet_frame_or_nothing() {
    let run = |bytes: &[u8]| {
        let mut memory = [const { FragmentContext::new() }; LEAST_CONTEXTS];
        let mut fragments = Fragments::new(&mut memory, WITHIN);
        let (head, tail) = bytes.split_at(bytes.len() / 2);
        fragments.join(&part(A, 7, 0, head), at(1))?;
        fragments.join(&last(part(A, 7, 1, tail)), at(1)).map(drop)
    };
    assert_eq!(run(&msdu(&[9; 1500])), Ok(()));
    assert_eq!(run(&msdu(&[9; 1501])), Err(FragmentRefused::TooLong));
    assert_eq!(run(&msdu(&[])), Ok(()));
    assert_eq!(run(&msdu(&[])[..7]), Err(FragmentRefused::NoEtherType));
    let mut other = msdu(&[1, 2]);
    other[2] = 0;
    assert_eq!(run(&other), Err(FragmentRefused::NoEtherType));
    // What an earlier MSDU left in the context is no header of this one.
    let mut memory = [const { FragmentContext::new() }; LEAST_CONTEXTS];
    let mut fragments = Fragments::new(&mut memory, WITHIN);
    let joined = fragments
        .join(&last(part(A, 1, 0, &msdu(&[3; 9]))), at(1))
        .unwrap();
    assert_eq!(read(&mut fragments, joined), [3; 9]);
    assert_eq!(
        fragments.join(&last(part(A, 2, 0, &[0xaa])), at(1)),
        Err(FragmentRefused::NoEtherType)
    );
}

/// Whatever fragments come, a whole MSDU is the parts of one lane and one
/// number in their order, and nothing panics.
fn run(count: usize) {
    let seed = [0, 0, 1, 0, 0, 1, 1, 1, 1, 0, 0, 2];
    oer_protocols_ieee80211_wire::fuzz::inputs(&[&seed], count, 120, |bytes| {
        let mut memory = [const { FragmentContext::new() }; LEAST_CONTEXTS];
        let mut fragments = Fragments::new(&mut memory, WITHIN);
        // What the world sent of each lane's MSDU since its first fragment.
        let mut sent: Vec<((u8, u8), Vec<u8>)> = Vec::new();
        for (step, &[who, which, more]) in bytes.as_chunks::<3>().0.iter().enumerate() {
            let (transmitter, number) = (if who & 1 == 0 { A } else { B }, which & 3);
            let id = (who & 1, (who >> 1) & 3);
            let bytes = if number == 0 {
                msdu(&[u8::try_from(step).unwrap_or(0)])
            } else {
                std::vec![u8::try_from(step).unwrap_or(0); 3]
            };
            let mut fragment = part(transmitter, u16::from(id.1), number, &bytes);
            if more & 1 != 0 {
                fragment = last(fragment);
            }
            if number == 0 {
                sent.retain(|((lane, _), _)| *lane != id.0);
                sent.push((id, bytes.clone()));
            } else if let Some((_, so_far)) = sent.iter_mut().find(|(seen, _)| *seen == id) {
                so_far.extend_from_slice(&bytes);
            } else {
                // A fragment whose first was not sent joins nothing.
            }
            if let Ok(joined @ Joined::Whole(..)) = fragments.join(&fragment, at(1)) {
                let payload = read(&mut fragments, joined);
                let (_, expected) = sent.iter().find(|(seen, _)| *seen == id).unwrap();
                assert_eq!(expected, &msdu(&payload));
            }
        }
    });
}

#[test]
fn any_fragments_never_panic() {
    run(oer_protocols_ieee80211_wire::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn any_fragments_never_panic_full() {
    run(oer_protocols_ieee80211_wire::fuzz::FULL);
}
