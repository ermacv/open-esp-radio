use super::*;

const WINDOW: usize = 64;
const SLOTS: usize = 34;

type Buffer = RxReorderBuffer<WINDOW, SLOTS>;

fn seq(value: u16) -> SequenceNumber {
    SequenceNumber::new(value).unwrap()
}

fn frame(sequence: u16, slot: u8) -> RxReorderMpdu {
    RxReorderMpdu {
        sequence: seq(sequence),
        slot,
    }
}

/// A window of `MPDUS` in a buffer of `MOST`.
fn window<const MPDUS: u16, const MOST: usize>() -> WindowWithin<MOST> {
    WindowWithin::of(BlockAckWindow::constant::<MPDUS>())
}

/// What one operation released, in the order it was given, and what it did.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct Release {
    frames: std::vec::Vec<RxReorderMpdu>,
    pub(super) missing: u16,
    pub(super) received: Received,
}

impl Release {
    fn of(moved: RxReorderMoved, frames: std::vec::Vec<RxReorderMpdu>) -> Self {
        assert_eq!(moved.released.get(), frames.len(), "each is counted once");
        Self {
            frames,
            missing: moved.missing,
            received: moved.received,
        }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = RxReorderMpdu> + '_ {
        self.frames.iter().copied()
    }
}

/// The buffer's operations with what they release in a list.
pub(super) trait Lists {
    fn ingest(&mut self, frame: RxReorderMpdu) -> Result<Release, RxReorderError> {
        self.ingest_as(frame, Stay::Allowed)
    }
    fn ingest_as(&mut self, frame: RxReorderMpdu, stay: Stay) -> Result<Release, RxReorderError>;
    fn expired(&mut self) -> Release;
    fn moved_to(&mut self, start: SequenceNumber) -> Option<Release>;
    fn given_up(&mut self) -> Option<Release>;
    fn stopped(&mut self) -> Release;
}

impl<const W: usize, const S: usize> Lists for RxReorderBuffer<W, S> {
    fn ingest_as(&mut self, frame: RxReorderMpdu, stay: Stay) -> Result<Release, RxReorderError> {
        let mut out = std::vec::Vec::new();
        let moved = self.admit(frame)?.take(stay, |mpdu| out.push(mpdu));
        assert_eq!(moved.held, self.occupied());
        Ok(Release::of(moved, out))
    }
    fn expired(&mut self) -> Release {
        let mut out = std::vec::Vec::new();
        let moved = self.expire_gap(|mpdu| out.push(mpdu));
        Release::of(moved, out)
    }
    fn moved_to(&mut self, start: SequenceNumber) -> Option<Release> {
        let mut out = std::vec::Vec::new();
        let moved = self.move_window_to(start, |mpdu| out.push(mpdu))?;
        Some(Release::of(moved, out))
    }
    fn given_up(&mut self) -> Option<Release> {
        let mut out = std::vec::Vec::new();
        let moved = self.give_up_holes(|mpdu| out.push(mpdu))?;
        Some(Release::of(moved, out))
    }
    fn stopped(&mut self) -> Release {
        let mut out = std::vec::Vec::new();
        let moved = self.stop(|mpdu| out.push(mpdu));
        Release::of(moved, out)
    }
}

/// Whether `release` holds exactly `expected`, in order.
fn releases(release: &Release, expected: &[RxReorderMpdu]) -> bool {
    release.iter().eq(expected.iter().copied())
}

#[test]
fn in_order_frames_are_released_immediately() {
    let mut reorder = Buffer::new(seq(10), window::<64, _>());
    let release = reorder.ingest(frame(10, 0)).unwrap();
    assert!(releases(&release, &[frame(10, 0)]));
    assert_eq!(reorder.next_sequence(), seq(11));
    assert_eq!(reorder.occupied().get(), 0);
}

/// What became of the received MPDU: one in order is released, with the
/// run behind it; an operation that received none, a gap's timeout or a
/// stop, says so.
#[test]
fn an_in_order_mpdu_is_released_and_an_operation_without_one_received_nothing() {
    let mut reorder = Buffer::new(seq(10), window::<64, _>());
    assert_eq!(
        reorder.ingest(frame(10, 0)).unwrap().received,
        Received::Released
    );
    assert_eq!(
        reorder.ingest(frame(12, 2)).unwrap().received,
        Received::Buffered
    );
    let run = reorder.ingest(frame(11, 1)).unwrap();
    assert_eq!(run.received, Received::Released);
    assert!(releases(&run, &[frame(11, 1), frame(12, 2)]));
    reorder.ingest(frame(14, 4)).unwrap();
    let expired = reorder.expired();
    assert_eq!(expired.received, Received::Nothing);
    assert!(releases(&expired, &[frame(14, 4)]));
    reorder.ingest(frame(16, 6)).unwrap();
    let stopped = reorder.stopped();
    assert_eq!(stopped.received, Received::Nothing);
    assert!(releases(&stopped, &[frame(16, 6)]));
}

/// An MPDU that may not stay does what a request to its number and then its arrival do: over every
/// set of what a window of four holds, and every distance to twice that. It is never buffered, and
/// one that the window does not take moves nothing.
#[test]
fn an_mpdu_that_may_not_stay_begins_the_window_at_itself() {
    const START: u16 = 4094;
    for held in 0_u16..16 {
        for distance in 0..8 {
            let of = |at: u16| frame((START + at) % 4096, u8::try_from(at).unwrap());
            let mut now = Buffer::new(seq(START), window::<4, _>());
            let mut stepwise = Buffer::new(seq(START), window::<4, _>());
            // The window's start is always missing.
            for at in (1..4).filter(|at| held & (1 << at) != 0) {
                now.ingest(of(at)).unwrap();
                stepwise.ingest(of(at)).unwrap();
            }
            let arrives = of(distance);
            if held & 0b1110 & (1 << distance) != 0 {
                let again = RxReorderMpdu {
                    slot: 30,
                    ..arrives
                };
                let refused = now.ingest_as(again, Stay::Never);
                assert_eq!(
                    refused,
                    Err(RxReorderError::DuplicateSequence(again.sequence))
                );
                assert_eq!(now.next_sequence(), seq(START), "a repeat moves nothing");
                continue;
            }
            // To the number before it, so that what is buffered behind it stays for its arrival.
            let mut expected = std::vec::Vec::new();
            let mut missing = 0;
            for at in 1..=distance {
                if let Some(moved) = stepwise.moved_to(of(at).sequence) {
                    expected.extend(moved.iter());
                    missing += moved.missing;
                }
            }
            let came = stepwise.ingest(arrives).unwrap();
            expected.extend(came.iter());
            let went = now.ingest_as(arrives, Stay::Never).unwrap();
            assert!(releases(&went, &expected), "{held:#b} {distance}");
            assert_eq!(went.received, Received::Released);
            assert_eq!(went.missing, missing + came.missing, "{held:#b} {distance}");
            assert_eq!(now.next_sequence(), stepwise.next_sequence());
            assert_eq!(now.occupied(), stepwise.occupied());
        }
    }
}

#[test]
fn an_mpdu_passes_at_once_only_without_a_buffered_successor() {
    let mut reorder = RxReorderBuffer::<WINDOW, 65>::new(seq(100), window::<16, _>());
    assert_eq!(reorder.pass(frame(100, 64).sequence), Passage::AtOnce);
    assert_eq!(reorder.next_sequence(), seq(101));
    assert_eq!(reorder.pass(frame(103, 64).sequence), Passage::Admission);
    assert!(reorder.ingest(frame(102, 2)).unwrap().received == Received::Buffered);
    assert_eq!(reorder.pass(frame(101, 64).sequence), Passage::Admission);
    let release = reorder.ingest(frame(101, 64)).unwrap();
    assert!(releases(&release, &[frame(101, 64), frame(102, 2)]));
}

#[test]
fn a_gap_is_buffered_and_then_released_in_sequence_order() {
    let mut reorder = Buffer::new(seq(100), window::<64, _>());
    assert!(reorder.ingest(frame(102, 2)).unwrap().received == Received::Buffered);
    assert!(reorder.ingest(frame(101, 1)).unwrap().received == Received::Buffered);
    let release = reorder.ingest(frame(100, 0)).unwrap();
    assert!(releases(
        &release,
        &[frame(100, 0), frame(101, 1), frame(102, 2)]
    ));
    assert_eq!(reorder.next_sequence(), seq(103));
}

#[test]
fn a_window_advance_releases_buffered_frames_and_counts_the_missing() {
    let mut reorder = Buffer::new(seq(0), window::<64, _>());
    reorder.ingest(frame(2, 2)).unwrap();
    reorder.ingest(frame(31, 31)).unwrap();
    let release = reorder.ingest(frame(1000, 1)).unwrap();
    assert!(releases(&release, &[frame(2, 2), frame(31, 31)]));
    let advance = 1000 - 64 + 1;
    assert_eq!(release.missing, advance - 2);
    assert_eq!(release.received, Received::Buffered);
    assert_eq!(reorder.next_sequence(), seq(advance));
}

#[test]
fn gap_expiry_skips_only_the_current_gap() {
    let mut reorder = Buffer::new(seq(20), window::<8, _>());
    reorder.ingest(frame(22, 2)).unwrap();
    reorder.ingest(frame(23, 3)).unwrap();
    let release = reorder.expired();
    assert_eq!(release.missing, 2);
    assert!(releases(&release, &[frame(22, 2), frame(23, 3)]));
    assert_eq!(reorder.next_sequence(), seq(24));
}

#[test]
fn sequence_wrap_and_stale_rejection_are_unambiguous() {
    let mut reorder = Buffer::new(seq(0x0fff), window::<8, _>());
    reorder.ingest(frame(0, 1)).unwrap();
    let release = reorder.ingest(frame(0x0fff, 0)).unwrap();
    assert!(releases(&release, &[frame(0x0fff, 0), frame(0, 1)]));
    assert_eq!(
        reorder.ingest(frame(0x0fff, 2)),
        Err(RxReorderError::Behind(frame(0x0fff, 2).sequence))
    );
}

#[test]
fn a_window_of_one_retains_nothing() {
    let mut singleton = RxReorderBuffer::<WINDOW, 1>::new(seq(10), window::<1, _>());
    assert!(singleton.ingest(frame(20, 0)).unwrap().received != Received::Buffered);
}

#[test]
fn a_slot_cannot_be_owned_twice_or_leave_its_domain() {
    let mut reorder = Buffer::new(seq(1), window::<8, _>());
    reorder.ingest(frame(2, 4)).unwrap();
    assert_eq!(
        reorder.ingest(frame(3, 4)),
        Err(RxReorderError::SlotAlreadyOwned(4))
    );
    let last = u8::try_from(SLOTS - 1).unwrap();
    assert!(reorder.ingest(frame(3, last)).is_ok());
    assert_eq!(
        reorder.ingest(frame(4, u8::try_from(SLOTS).unwrap())),
        Err(RxReorderError::InvalidSlot(u8::try_from(SLOTS).unwrap()))
    );
}

#[test]
fn the_window_is_bounded_by_the_buffer_capacity() {
    let of = |window| RxReorderBuffer::<8, SLOTS>::new(seq(0), window).window();
    assert_eq!(of(window::<7, _>()).get(), 7);
    assert_eq!(of(window::<9, _>()).get(), 8);
    assert_eq!(of(WindowWithin::WHOLE).get(), 8);
    // A window of no positions is no window.
    assert_eq!(BlockAckWindow::new(0), None);
}

#[test]
fn a_small_capacity_reorders_within_its_window() {
    let mut reorder = RxReorderBuffer::<8, SLOTS>::new(seq(4090), window::<8, _>());
    reorder.ingest(frame(4093, 3)).unwrap();
    reorder.ingest(frame(4095, 5)).unwrap();
    let release = reorder.ingest(frame(4090, 0)).unwrap();
    assert!(releases(&release, &[frame(4090, 0)]));
    // Sequence 5 lies ten past the start 4091: the window advances by three
    // to end at it, releasing 4093 and passing the missing 4091 and 4092.
    let release = reorder.ingest(frame(5, 7)).unwrap();
    assert!(releases(&release, &[frame(4093, 3)]));
    assert_eq!(release.missing, 2);
    assert_eq!(release.received, Received::Buffered);
    assert_eq!(reorder.next_sequence(), seq(4094));
    // 4094 completes the run through the buffered 4095.
    let release = reorder.ingest(frame(4094, 4)).unwrap();
    assert!(releases(&release, &[frame(4094, 4), frame(4095, 5)]));
}

#[test]
fn stop_releases_every_buffered_slot_in_sequence_order() {
    let mut reorder = Buffer::new(seq(4094), window::<8, _>());
    reorder.ingest(frame(1, 3)).unwrap();
    reorder.ingest(frame(4095, 1)).unwrap();
    let release = reorder.stopped();
    assert!(releases(&release, &[frame(4095, 1), frame(1, 3)]));
    assert_eq!(reorder.occupied().get(), 0);
}

/// Every hole given up at once: all that is buffered leaves in order, also in the
/// window's last place and across the numbers' wrap, and the window begins after
/// the last of it.
#[test]
fn holes_given_up_release_everything_and_the_window_begins_after_it() {
    let mut reorder = Buffer::new(seq(4_094), window::<8, _>());
    assert!(reorder.given_up().is_none());
    assert_eq!(reorder.next_sequence(), seq(4_094));
    for (sequence, slot) in [(4_095, 1), (1, 2), (5, 3)] {
        reorder.ingest(frame(sequence, slot)).unwrap();
    }
    let release = reorder.given_up().unwrap();
    assert!(releases(
        &release,
        &[frame(4_095, 1), frame(1, 2), frame(5, 3)]
    ));
    assert_eq!(release.missing, 5);
    assert_eq!(reorder.next_sequence(), seq(6));
    assert_eq!(reorder.occupied().get(), 0);
}

#[test]
fn a_block_ack_request_releases_frames_before_its_start_then_the_run_from_it() {
    let mut reorder = RxReorderBuffer::<WINDOW, 40>::new(seq(10), window::<8, _>());
    reorder.ingest(frame(11, 1)).unwrap();
    reorder.ingest(frame(13, 3)).unwrap();
    reorder.ingest(frame(14, 4)).unwrap();
    let release = reorder.moved_to(seq(13)).unwrap();
    assert!(releases(
        &release,
        &[frame(11, 1), frame(13, 3), frame(14, 4)]
    ));
    assert_eq!(release.missing, 2);
    assert_eq!(reorder.next_sequence(), seq(15));
}

#[test]
fn a_block_ack_request_at_or_behind_the_window_start_is_ignored() {
    let mut reorder = RxReorderBuffer::<WINDOW, 40>::new(seq(100), window::<8, _>());
    assert!(reorder.moved_to(seq(100)).is_none());
    assert!(reorder.moved_to(seq(99)).is_none());
    assert!(reorder.moved_to(seq(100 + 2048)).is_none());
    assert_eq!(reorder.next_sequence(), seq(100));
}

#[test]
fn a_non_power_of_two_window_keeps_distinct_sequences_across_wrap() {
    let mut reorder = RxReorderBuffer::<3, 3>::new(seq(4094), window::<3, _>());
    assert!(reorder.ingest(frame(4095, 1)).unwrap().received == Received::Buffered);
    assert!(reorder.ingest(frame(0, 2)).unwrap().received == Received::Buffered);
    let release = reorder.ingest(frame(4094, 0)).unwrap();
    assert!(releases(
        &release,
        &[frame(4094, 0), frame(4095, 1), frame(0, 2)]
    ));
    assert_eq!(reorder.next_sequence(), seq(1));
    assert_eq!(reorder.occupied().get(), 0);
    assert!(reorder.stopped().iter().next().is_none());
}

/// An MPDU that is admitted and not taken changed nothing.
#[test]
fn an_admission_let_go_changes_nothing() {
    let mut reorder = Buffer::new(seq(100), window::<8, _>());
    reorder.ingest(frame(102, 2)).unwrap();
    for sequence in [100, 101, 103, 500] {
        assert!(reorder.admit(frame(sequence, 7)).is_ok());
        assert_eq!(reorder.next_sequence(), seq(100));
        assert_eq!(reorder.occupied().get(), 1);
    }
    assert!(releases(&reorder.stopped(), &[frame(102, 2)]));
}

#[test]
fn one_input_returns_a_full_window_without_losing_or_repeating_any_slot() {
    fn check<const N: usize>() {
        for start in [0, 4090, 4095] {
            // Both closing the initial gap and moving past it can release
            // all N frames, including the frame supplied by this input.
            for received_offset in [0, N] {
                let start = seq(start);
                let mut reorder = RxReorderBuffer::<N, 64>::new(start, WindowWithin::WHOLE);
                for offset in (1..N).rev() {
                    let release = reorder
                        .ingest(RxReorderMpdu {
                            sequence: start.wrapping_add(u16::try_from(offset).unwrap()),
                            slot: u8::try_from(offset).unwrap(),
                        })
                        .unwrap();
                    assert_eq!(release.received, Received::Buffered);
                    assert_eq!(release.iter().count(), 0);
                }
                let release = reorder
                    .ingest(RxReorderMpdu {
                        sequence: start.wrapping_add(u16::try_from(received_offset).unwrap()),
                        slot: 0,
                    })
                    .unwrap();
                let first_offset = usize::from(received_offset != 0);
                let expected = (first_offset..first_offset + N).map(|offset| RxReorderMpdu {
                    sequence: start.wrapping_add(u16::try_from(offset).unwrap()),
                    slot: u8::try_from(offset % N).unwrap(),
                });
                assert!(release.iter().eq(expected));
                assert_ne!(release.received, Received::Buffered);
                assert_eq!(release.missing, u16::try_from(first_offset).unwrap());
                assert_eq!(reorder.occupied().get(), 0);
                assert_eq!(
                    reorder.next_sequence(),
                    start.wrapping_add(u16::try_from(first_offset + N).unwrap())
                );
                assert!(reorder.stopped().iter().next().is_none());
            }
        }
    }
    check::<1>();
    check::<3>();
    check::<5>();
    check::<8>();
    check::<63>();
    check::<64>();
}

#[test]
fn every_drain_returns_all_retained_slots_at_the_capacity_boundary() {
    for operation in 0..3 {
        let start = seq(4090);
        let mut reorder = RxReorderBuffer::<64, 64>::new(start, window::<64, _>());
        for offset in (1..64).rev() {
            assert!(
                reorder
                    .ingest(RxReorderMpdu {
                        sequence: start.wrapping_add(offset),
                        slot: u8::try_from(offset).unwrap(),
                    })
                    .unwrap()
                    .received
                    == Received::Buffered
            );
        }
        let release = match operation {
            0 => reorder.expired(),
            1 => reorder.moved_to(start.wrapping_add(32)).unwrap(),
            2 => reorder.stopped(),
            _ => panic!("the loop names operations 0 through 2"),
        };
        assert!(release.iter().eq((1..64).map(|offset| RxReorderMpdu {
            sequence: start.wrapping_add(offset),
            slot: u8::try_from(offset).unwrap(),
        })));
        assert_eq!(reorder.occupied().get(), 0);
        assert!(reorder.stopped().iter().next().is_none());
        let next = reorder.next_sequence();
        let received = RxReorderMpdu {
            sequence: next,
            slot: 63,
        };
        assert!(releases(&reorder.ingest(received).unwrap(), &[received]));
        assert_eq!(reorder.occupied().get(), 0);
    }
}

#[test]
fn every_refusal_preserves_the_window_and_its_retained_slot() {
    for refused in [frame(103, 7), frame(102, 6), frame(104, 34), frame(99, 6)] {
        let mut reorder = Buffer::new(seq(100), window::<8, _>());
        assert!(reorder.ingest(frame(102, 7)).unwrap().received == Received::Buffered);
        assert!(reorder.ingest(refused).is_err());
        assert_eq!(reorder.next_sequence(), seq(100));
        assert_eq!(reorder.occupied().get(), 1);
        assert!(releases(&reorder.stopped(), &[frame(102, 7)]));
    }
}

/// One operation script: the window and starting sequence, then four bytes
/// per operation (kind, sequence low and high byte, slot). The sequence
/// numbers are what received MPDUs and BlockAckReqs carry.
fn script(window: u8, start: u16, operations: &[(u8, u16, u8)]) -> std::vec::Vec<u8> {
    let mut bytes = std::vec![window];
    bytes.extend_from_slice(&start.to_le_bytes());
    for &(kind, sequence, slot) in operations {
        bytes.push(kind);
        bytes.extend_from_slice(&sequence.to_le_bytes());
        bytes.push(slot);
    }
    bytes
}

/// Run one script against a buffer of this capacity and check that every
/// release stays inside the window.
fn run_script<const CAPACITY: usize, const SLOT_CAPACITY: usize>(bytes: &[u8]) {
    let Some((&[window, start0, start1], operations)) = bytes.split_first_chunk() else {
        return;
    };
    let start = SequenceNumber::ZERO.wrapping_add(u16::from_le_bytes([start0, start1]));
    let Some(window) = BlockAckWindow::new(u16::from(window) % 70) else {
        return;
    };
    let mut reorder =
        RxReorderBuffer::<CAPACITY, SLOT_CAPACITY>::new(start, WindowWithin::of(window));
    let window = usize::from(reorder.window().get());
    let check = |release: &Release, reorder: &RxReorderBuffer<CAPACITY, SLOT_CAPACITY>| {
        assert!(release.iter().count() <= CAPACITY);
        assert!(reorder.occupied().get() <= window);
    };
    for operation in operations.chunks_exact(4) {
        let [kind, low, high, slot]: [u8; 4] = operation.try_into().unwrap();
        let sequence = SequenceNumber::ZERO.wrapping_add(u16::from_le_bytes([low, high]));
        let frame = RxReorderMpdu { sequence, slot };
        match kind % 7 {
            0 | 1 => {
                if let Ok(release) = reorder.ingest(frame) {
                    check(&release, &reorder);
                }
            }
            2 => {
                let _ = reorder.pass(sequence);
            }
            3 => {
                if let Some(release) = reorder.moved_to(sequence) {
                    check(&release, &reorder);
                }
            }
            4 => {
                check(&reorder.stopped(), &reorder);
                reorder = RxReorderBuffer::new(sequence, WindowWithin::of(reorder.window()));
            }
            5 => check(&reorder.expired(), &reorder),
            _ => check(&reorder.stopped(), &reorder),
        }
    }
}

fn reorder_scripts(count: usize) {
    let seeds = [
        // In order, a gap filled out of order, and a window advance.
        script(
            64,
            100,
            &[
                (0, 102, 2),
                (0, 101, 1),
                (0, 100, 0),
                (2, 103, 3),
                (0, 1000, 4),
            ],
        ),
        // A small window across the sequence wrap, a gap expiry and a BAR.
        script(
            8,
            4090,
            &[
                (0, 4092, 2),
                (0, 4095, 5),
                (5, 0, 0),
                (0, 1, 1),
                (3, 6, 0),
                (6, 0, 0),
            ],
        ),
        // A stale first aggregate rebases the window; duplicates refuse.
        script(
            16,
            2000,
            &[
                (4, 100, 1),
                (0, 103, 3),
                (0, 103, 4),
                (0, 104, 3),
                (4, 3000, 0),
            ],
        ),
    ];
    let seeds: std::vec::Vec<&[u8]> = seeds.iter().map(std::vec::Vec::as_slice).collect();
    oer_protocols_ieee80211_wire::fuzz::inputs(&seeds, count, 96, |bytes| {
        run_script::<WINDOW, SLOTS>(bytes);
        // A capacity that does not divide the sequence space.
        run_script::<7, 9>(bytes);
    });
}

#[test]
fn received_sequences_never_panic() {
    reorder_scripts(oer_protocols_ieee80211_wire::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn received_sequences_never_panic_full() {
    reorder_scripts(oer_protocols_ieee80211_wire::fuzz::FULL);
}
