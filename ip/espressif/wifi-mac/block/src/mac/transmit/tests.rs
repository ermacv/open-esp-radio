//! What each value of a program puts into the queue's words, how a queue's end
//! is read, and what an abort does.

use core::num::NonZeroU16;

use oer_portable_machine_model::Read;
use oer_portable_memory_dma::DmaRef;
use oer_portable_time_contracts_settle::{SettleCounter, SettleLimit};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Length;
use oer_portable_values_bounded::bits::{U8, U16};
use oer_portable_values_counter::{Reading, Ticks};

use super::start_tests::Memory;
use super::*;
use crate::mac::tests::{Registers, read, read_answered, same, same_answered};
use crate::mac::values::MacKeyEntryIndex;
use crate::registers::{
    AcknowledgeMacTxCompletionConsumed, complete_state, control_n, queue_state,
};

const HEAD: u32 = 0x2f01_2344;

fn head() -> DmaRef<WifiTxDmaDescriptor<Memory>> {
    DmaRef::model(HEAD)
}

/// The queue's values every program of these tests carries.
fn queue_settings() -> MacTxQueueSettings {
    MacTxQueueSettings {
        timeout: MacTxTimeout::time_units(U16::<11>::constant::<0x456>()),
        scheduler_priority: Pti::from_bits(U32::constant::<0x5>()),
        packet_priority: Pti::from_bits(U32::constant::<0x6>()),
        priority_count: MacTxPtiCount::from_bits(U32::constant::<0x789>()),
        aifsn: MacAifsn::slots(U8::<4>::constant::<0x2>()),
        backoff: MacBackoff::slots(U16::<10>::constant::<0x0f>()),
        interface: Interface::Station,
        key: MacTxKey::entry(MacKeyEntryIndex::new(0x11).expect("an entry of the table")),
    }
}

fn legacy_program() -> MacLegacyTxProgram {
    MacLegacyTxProgram::new(MacLegacyTxParameters {
        control: MacTxControlFrame {
            protection: MacTxProtection::None,
            rate: MacLegacyRate::Ofdm6M,
            power_primary: MacTxPowerCode::new(0x21),
            power_alternate: MacTxPowerCode::new(0x22),
        },
        rate: MacLegacyRate::Ofdm24M,
        // An MPDU of 287 octets: the signal is 0x123 with its FCS.
        length: MacLegacyLength::of_psdu(TxPsdu::of(
            Length::<2304>::constant::<287>(),
            TxMic::None,
        )),
        data_power: MacTxPowerCode::new(0x33),
        response: MacLegacyTxResponse::Ack,
        queue: queue_settings(),
    })
}

/// A read-only word that reads ones: the alternate result is the one read, and
/// the bits past the model's names are kept.
#[test]
fn a_completion_is_read_from_the_alternate_result_after_a_trigger_based_send() {
    let completion = read(u32::MAX, |mac| {
        mac.take_mac_tx_completion(MacTxCompleted {
            queue: MacTxQueueIndex::One,
        })
    });
    assert_eq!(completion.last_transmission(), MacTxFlow::TriggerBased);
    assert_eq!(completion.flow(), MacTxFlow::TriggerBased);
    assert_eq!(
        completion.status(),
        MacTxCompletionStatus::Unnamed(U32::constant::<0xf>())
    );
    assert_eq!(completion.detail(), 0xff);
    assert_eq!(completion.trigger_based_packet_count(), 0x7f);
    assert_eq!(completion.secondary_trigger_based_packet_count(), 0x7f);
}

/// Each queue's words, its own: the packet count, the three results at its bank,
/// the flow's bit, and the clear word written back with the queue's bit beside
/// what it read.
#[test]
fn a_completion_is_taken_from_its_queue_s_words() {
    const EVENTS: [AcknowledgeMacTxCompletionConsumed; 4] = [
        AcknowledgeMacTxCompletionConsumed::Queue0,
        AcknowledgeMacTxCompletionConsumed::Queue1,
        AcknowledgeMacTxCompletionConsumed::Queue2,
        AcknowledgeMacTxCompletionConsumed::Queue3,
    ];
    for ((queue, event), bank) in MacTxQueueIndex::ALL.into_iter().zip(EVENTS).zip([
        Index::constant::<3>(),
        Index::constant::<2>(),
        Index::constant::<1>(),
        Index::constant::<0>(),
    ]) {
        same(
            |mac| {
                mac.take_mac_tx_completion(MacTxCompleted { queue });
            },
            |mac| {
                let block = &mac.block_ack;
                match queue {
                    MacTxQueueIndex::Zero => {
                        block.read_tx_queue_information_q0();
                    }
                    MacTxQueueIndex::One => {
                        block.read_tx_queue_information_q1();
                    }
                    MacTxQueueIndex::Two => {
                        block.read_tx_queue_information_q2();
                    }
                    MacTxQueueIndex::Three => {
                        block.read_tx_queue_information_q3();
                    }
                }
                mac.tx_completion.read_aux_c(bank);
                mac.tx_completion.read_primary(bank);
                mac.tx_completion.read_alternate(bank);
                let common = &mut mac.tx_common;
                common.read_queue_state();
                let held = common.sample_acknowledge_mac_tx_completion();
                common.acknowledge_acknowledge_mac_tx_completion(held, Some(event));
                common.order(Fence::All);
            },
        );
    }
}

/// The BlockAck beside a completion is its queue's own four words: a number, a
/// sequence, the bitmap's halves, and whether it came.
#[test]
fn a_captured_block_ack_is_read_from_its_queue_s_words() {
    // Each word answers another number: its offset, in every nibble's reach.
    fn numbered(read: &Read) -> u32 {
        read.offset.get().wrapping_mul(0x0101_0107) ^ 0x8421_0000
    }
    for queue in MacTxQueueIndex::ALL {
        let block_ack = read_answered(numbered, |mac| {
            mac.take_mac_block_ack_completion(MacTxCompleted { queue })
        });
        let (sequence, low, high, received) = read_answered(numbered, |mac| {
            let words = &mac.block_ack;
            match queue {
                MacTxQueueIndex::Zero => (
                    words
                        .read_tx_block_ack_control_sequence_q0()
                        .starting_sequence(),
                    words.read_tx_block_ack_bitmap_low_q0().bitmap(),
                    words.read_tx_block_ack_bitmap_high_q0().bitmap(),
                    words
                        .read_tx_block_ack_transmitter_address_high_q0()
                        .block_ack_received(),
                ),
                MacTxQueueIndex::One => (
                    words
                        .read_tx_block_ack_control_sequence_q1()
                        .starting_sequence(),
                    words.read_tx_block_ack_bitmap_low_q1().bitmap(),
                    words.read_tx_block_ack_bitmap_high_q1().bitmap(),
                    words
                        .read_tx_block_ack_transmitter_address_high_q1()
                        .block_ack_received(),
                ),
                MacTxQueueIndex::Two => (
                    words
                        .read_tx_block_ack_control_sequence_q2()
                        .starting_sequence(),
                    words.read_tx_block_ack_bitmap_low_q2().bitmap(),
                    words.read_tx_block_ack_bitmap_high_q2().bitmap(),
                    words
                        .read_tx_block_ack_transmitter_address_high_q2()
                        .block_ack_received(),
                ),
                MacTxQueueIndex::Three => (
                    words
                        .read_tx_block_ack_control_sequence_q3()
                        .starting_sequence(),
                    words.read_tx_block_ack_bitmap_low_q3().bitmap(),
                    words.read_tx_block_ack_bitmap_high_q3().bitmap(),
                    words
                        .read_tx_block_ack_transmitter_address_high_q3()
                        .block_ack_received(),
                ),
            }
        });
        assert_eq!(
            u32::from(block_ack.block_ack_starting_sequence()),
            sequence.get()
        );
        assert_eq!(
            block_ack.block_ack_bitmap().to_le_bytes(),
            [low.to_le_bytes(), high.to_le_bytes()].concat()[..]
        );
        assert_eq!(block_ack.block_ack_received(), received);
    }
    assert!(
        !read(0, |mac| mac
            .read_tx_block_ack_observation(MacTxQueueIndex::Zero))
        .block_ack_received
    );
    assert!(
        read(u32::MAX, |mac| mac
            .read_tx_block_ack_observation(MacTxQueueIndex::Zero))
        .block_ack_received
    );
}

/// An ordinary queue's word of the eight HE ones: the upper four, in reverse.
#[test]
fn the_ordinary_queues_are_the_upper_half_of_the_he_ones() {
    assert_eq!(
        MacTxQueueIndex::ALL.map(|queue| queue::he_queue_control(queue).get()),
        [7, 6, 5, 4]
    );
}

/// The answer that gives `value` to the word at `OFFSET` and zero to the rest.
fn only<const OFFSET: usize, const VALUE: u32>(read: &Read) -> u32 {
    if usize::try_from(read.offset.get()) == Ok(OFFSET) {
        VALUE
    } else {
        0
    }
}

/// The flow is the queue's own bit's of the state.
#[test]
fn a_completion_s_flow_is_its_queue_s_bit() {
    const RAISED: u32 = queue_state::TRIGGER_FLOW_QUEUE_2_MASK;
    for queue in MacTxQueueIndex::ALL {
        let completion = read_answered(only::<{ queue_state::OFFSET }, RAISED>, |mac| {
            mac.take_mac_tx_completion(MacTxCompleted { queue })
        });
        let expected = match queue {
            MacTxQueueIndex::Two => MacTxFlow::TriggerBased,
            MacTxQueueIndex::Zero | MacTxQueueIndex::One | MacTxQueueIndex::Three => {
                MacTxFlow::Ordinary
            }
        };
        assert_eq!(completion.flow(), expected, "{queue:?}");
        assert_eq!(completion.last_transmission(), MacTxFlow::Ordinary);
    }
}

/// One read answers for each queue: its completion first, its timeout edge
/// without one, each given once; it writes nothing.
#[test]
fn what_ended_is_read_of_the_four_queues_at_once() {
    let two = MacTxQueueIndex::Two;
    for (word, expected) in [
        (0, [None, None]),
        (
            u32::MAX,
            [
                Some(MacTxEnd::Completed(MacTxCompleted { queue: two })),
                Some(MacTxEnd::TimedOut(MacTxTimedOut { queue: two })),
            ],
        ),
    ] {
        let mut ends = read(word, |mac| mac.mac_tx_ends());
        for end in expected {
            assert_eq!(ends.take(two), end);
        }
        assert_eq!(ends.take(two), None, "given once");
    }
    same(
        |mac| {
            mac.mac_tx_ends();
        },
        |mac| {
            mac.tx_common.read_complete_state();
            mac.tx_common.read_queue_state();
        },
    );
}

/// Each queue's end is its own bit's of each word: with one bit up, that queue
/// alone has an end, of that word's kind, and its snapshot alone the event.
#[test]
fn one_bit_up_ends_its_own_queue_alone() {
    /// The four queues' answers of a word, one bit up in each.
    macro_rules! each {
        ($word:ident: $($bit:ident),*) => {
            [$(only::<{ $word::OFFSET }, { $word::$bit }> as fn(&Read) -> u32),*]
        };
    }
    /// Which of the snapshot's three events rose.
    fn events(pending: MacTxQueuePending) -> [bool; 3] {
        [pending.completion(), pending.timeout(), pending.collision()]
    }
    /// A word's four answers, its end, and its event among the three.
    type Word = (
        [fn(&Read) -> u32; 4],
        fn(MacTxQueueIndex) -> Option<MacTxEnd>,
        [bool; 3],
    );
    let words: [Word; 3] = [
        (
            each!(complete_state: QUEUE_0_MASK, QUEUE_1_MASK, QUEUE_2_MASK, QUEUE_3_MASK),
            |queue| Some(MacTxEnd::Completed(MacTxCompleted { queue })),
            [true, false, false],
        ),
        (
            each!(queue_state: TIMEOUT_QUEUE_0_MASK, TIMEOUT_QUEUE_1_MASK, TIMEOUT_QUEUE_2_MASK, TIMEOUT_QUEUE_3_MASK),
            |queue| Some(MacTxEnd::TimedOut(MacTxTimedOut { queue })),
            [false, true, false],
        ),
        (
            each!(queue_state: COLLISION_QUEUE_0_MASK, COLLISION_QUEUE_1_MASK, COLLISION_QUEUE_2_MASK, COLLISION_QUEUE_3_MASK),
            |_| None,
            [false, false, true],
        ),
    ];
    for (answers, end, event) in words {
        for (raised, answer) in MacTxQueueIndex::ALL.into_iter().zip(answers) {
            let mut ends = read_answered(answer, |mac| mac.mac_tx_ends());
            for queue in MacTxQueueIndex::ALL {
                let up = queue == raised;
                let expected = if up { end(queue) } else { None };
                assert_eq!(ends.take(queue), expected, "{raised:?} up, {queue:?} asked");
                let snapshot = read_answered(answer, |mac| mac.ordinary_tx_queue_snapshot(queue));
                let expected = if up { event } else { [false; 3] };
                assert_eq!(
                    events(snapshot.pending),
                    expected,
                    "{raised:?} up, {queue:?}"
                );
            }
        }
    }
}

/// Each of the four codes has its own octet, and the activity its own bits.
#[test]
fn a_queue_s_snapshot_names_its_codes_and_the_mac_s_activity() {
    fn numbered(read: &Read) -> u32 {
        read.offset.get().wrapping_mul(0x0101_0107) ^ 0x8421_0000
    }
    for queue in MacTxQueueIndex::ALL {
        let snapshot = read_answered(numbered, |mac| mac.ordinary_tx_queue_snapshot(queue));
        let (power, activity) = read_answered(numbered, |mac| {
            (
                mac.tx_queue_vector.read_power(queue.bank()),
                mac.control.read_control().active_state(),
            )
        });
        let codes = snapshot.power_codes;
        assert_eq!(codes.data_primary.get(), power.data_primary());
        assert_eq!(codes.data_alternate.get(), power.data_alternate());
        assert_eq!(codes.rts_primary.get(), power.rts_primary());
        assert_eq!(codes.rts_alternate.get(), power.rts_alternate());
        assert_eq!(snapshot.mac_active_state, activity);
    }
}

/// A counter of one cycle a microsecond that moves one at every sample,
/// so a settle ends.
#[derive(Default)]
struct TickingClock {
    reads: core::cell::Cell<u32>,
}

impl TickingClock {
    fn elapsed(&self) -> Duration {
        Duration::from_micros(u64::from(self.reads.get().saturating_sub(1)))
    }
}

impl SettleCounter for TickingClock {
    type Counter = Self;
    fn cycles(&self, limit: SettleLimit) -> Ticks<Self> {
        Ticks::new(limit.micros())
    }
    fn sample(&self) -> Reading<Self> {
        let reads = self.reads.get();
        self.reads.set(reads + 1);
        Reading::new(reads)
    }
}

/// What an abort does up to its sample of VALID and after it, the queue in
/// `bank`: the CCA forced, the queue invalidated, the CCA released, the queue
/// disabled where it was `valid`, and the timeout's edge taken.
///
/// SOURCE(esp32s31): complete `libpp[lmac.o]::lmacStopTransmit`.
fn aborted_as(mac: &mut Registers<'_>, queue: MacTxQueueIndex, valid: bool) {
    let bank = queue.bank();
    mac.tx_common.modify_cca_control(|w| {
        w.set_force(U32::constant::<3>());
    });
    mac.tx_common.order(Fence::All);
    let control = &mut mac.tx_queue_control;
    control.read_control_n(bank);
    control.modify_control_n(bank, |w: &mut control_n::W<Memory>| {
        w.clear_valid();
    });
    mac.tx_common.modify_cca_control(|w| {
        w.set_force(U32::constant::<0>());
    });
    if valid {
        mac.tx_queue_control
            .modify_control_n(bank, |w: &mut control_n::W<Memory>| {
                w.clear_valid().clear_enable();
            });
    }
    mac.tx_common.read_queue_state();
}

/// Over words of ones the queue is valid and its timeout's edge is up; over
/// zeros it is neither.
#[test]
fn an_abort_settles_and_disables_a_queue_that_is_still_valid() {
    for queue in MacTxQueueIndex::ALL {
        let abort = |mac: &mut Registers<'_>| {
            let clock = TickingClock::default();
            let outcome =
                mac.abort_mac_tx::<Memory, _, _>(MacTxTimedOut { queue }, &clock, |_aborted| 7);
            // The vendor's delay ran whole.
            assert!(clock.elapsed() >= MAC_TX_ABORT_SETTLE.limit());
            outcome
        };
        assert_eq!(read(u32::MAX, abort), MacTxAbortOutcome::Aborted(7));
        assert_eq!(read(0, abort), MacTxAbortOutcome::OnAir);
        same_answered(
            |_| 0,
            |mac| {
                abort(mac);
            },
            |mac| {
                aborted_as(mac, queue, false);
                mac.tx_common.order(Fence::All);
            },
        );
        same_answered(
            |_| u32::MAX,
            |mac| {
                abort(mac);
            },
            |mac| {
                aborted_as(mac, queue, true);
                let common = &mut mac.tx_common;
                match queue {
                    MacTxQueueIndex::Zero => common.trigger_queue_state_clear_timeout_queue_0(),
                    MacTxQueueIndex::One => common.trigger_queue_state_clear_timeout_queue_1(),
                    MacTxQueueIndex::Two => common.trigger_queue_state_clear_timeout_queue_2(),
                    MacTxQueueIndex::Three => common.trigger_queue_state_clear_timeout_queue_3(),
                }
                common.order(Fence::All);
            },
        );
    }
}

/// A detach writes both bits zero and then reads that they are; one that still
/// reads set is refused.
#[test]
fn a_detach_is_refused_while_a_bit_still_reads_set() {
    let queue = MacTxQueueIndex::One;
    let detach = |mac: &mut Registers<'_>| mac.detach_completed_mac_tx::<Memory>(queue);
    assert_eq!(read(u32::MAX, detach), Ok(()));
    const AT: usize = control_n::OFFSET + 2 * control_n::STRIDE;
    for (answer, bit) in [
        (
            only::<AT, { control_n::VALID_MASK }> as fn(&Read) -> u32,
            "VALID",
        ),
        (only::<AT, { control_n::ENABLE_MASK }>, "ENABLE"),
    ] {
        assert_eq!(
            read_answered(answer, detach),
            Err(MacTxDetachStuck),
            "{bit}"
        );
    }
}

/// SOURCE(esp32s31): complete `libpp[hal_coex.o]::hal_set_tx_pti`: the
/// scheduler's priority, the lanes 2, 1, 0 and 3, and the count, each by a write
/// of its own.
#[test]
fn the_priorities_go_lane_by_lane_to_the_reversed_bank() {
    let pti = |value| Pti::new(value).expect("a four-bit PTI");
    same(
        |mac| {
            mac.set_tx_pti(
                MacTxQueueIndex::Three,
                MacTxPtiProgram {
                    scheduler_priority: pti(1),
                    pti_2: pti(2),
                    pti_1: pti(3),
                    pti_0: pti(4),
                    pti_3: pti(5),
                    count: MacTxPtiCount::new(0xabc).expect("a twelve-bit count"),
                },
            );
        },
        |mac| {
            let bank = Index::constant::<0>();
            mac.tx_queue_control.modify_config(bank, |w| {
                w.set_scheduler_priority(U32::constant::<1>());
            });
            let vectors = &mut mac.tx_queue_vector;
            vectors.modify_pti(bank, |w| {
                w.set_pti_2(U32::constant::<2>());
            });
            vectors.modify_pti(bank, |w| {
                w.set_pti_1(U32::constant::<3>());
            });
            vectors.modify_pti(bank, |w| {
                w.set_pti_0(U32::constant::<4>());
            });
            vectors.modify_pti(bank, |w| {
                w.set_pti_3(U32::constant::<5>());
            });
            vectors.modify_pti(bank, |w| {
                w.set_count(U32::constant::<0xabc>());
            });
        },
    );
}

/// SOURCE(esp32s31): complete `libpp[hal_mac_ctl.o]::hal_he_disable_rts_threshold`:
/// queue zero, the last bank, first.
#[test]
fn the_he_threshold_leaves_every_queue() {
    same(
        |mac| mac.disable_he_rts_threshold(),
        |mac| {
            for bank in [
                Index::constant::<3>(),
                Index::constant::<2>(),
                Index::constant::<1>(),
                Index::constant::<0>(),
            ] {
                mac.tx_queue_vector.modify_he_rts_control(bank, |w| {
                    w.set_he_rts_disabled();
                });
            }
        },
    );
}

#[test]
fn every_non_ht_rate_selects_the_models_rate_of_the_same_speed_and_preamble() {
    use MacDsssPreamble::{Long, Short};
    let table = [
        (
            MacLegacyRate::Dsss1M,
            PlcpRate::Dsss1mLong,
            RtsRate::Dsss1mLong,
        ),
        (
            MacLegacyRate::Dsss2M(Long),
            PlcpRate::Dsss2mLong,
            RtsRate::Dsss2mLong,
        ),
        (
            MacLegacyRate::Dsss2M(Short),
            PlcpRate::Dsss2mShort,
            RtsRate::Dsss2mShort,
        ),
        (
            MacLegacyRate::Cck5M5(Long),
            PlcpRate::Cck5m5Long,
            RtsRate::Cck5m5Long,
        ),
        (
            MacLegacyRate::Cck5M5(Short),
            PlcpRate::Cck5m5Short,
            RtsRate::Cck5m5Short,
        ),
        (
            MacLegacyRate::Cck11M(Long),
            PlcpRate::Cck11mLong,
            RtsRate::Cck11mLong,
        ),
        (
            MacLegacyRate::Cck11M(Short),
            PlcpRate::Cck11mShort,
            RtsRate::Cck11mShort,
        ),
        (MacLegacyRate::Ofdm6M, PlcpRate::Ofdm6m, RtsRate::Ofdm6m),
        (MacLegacyRate::Ofdm9M, PlcpRate::Ofdm9m, RtsRate::Ofdm9m),
        (MacLegacyRate::Ofdm12M, PlcpRate::Ofdm12m, RtsRate::Ofdm12m),
        (MacLegacyRate::Ofdm18M, PlcpRate::Ofdm18m, RtsRate::Ofdm18m),
        (MacLegacyRate::Ofdm24M, PlcpRate::Ofdm24m, RtsRate::Ofdm24m),
        (MacLegacyRate::Ofdm36M, PlcpRate::Ofdm36m, RtsRate::Ofdm36m),
        (MacLegacyRate::Ofdm48M, PlcpRate::Ofdm48m, RtsRate::Ofdm48m),
        (MacLegacyRate::Ofdm54M, PlcpRate::Ofdm54m, RtsRate::Ofdm54m),
    ];
    for (rate, plcp, rts) in table {
        assert_eq!(rate.plcp_rate(), plcp, "{rate:?}");
        assert_eq!(rate.rts_rate(), rts, "{rate:?}");
        assert_eq!(MacLegacyRate::from_plcp_rate(plcp), Some(rate), "{rate:?}");
        assert_eq!(
            MacLegacyRate::from_code(rate.code()),
            Some(rate),
            "{rate:?}"
        );
    }
    // An HT rate is no non-HT rate.
    assert_eq!(MacLegacyRate::from_plcp_rate(PlcpRate::HtLongMcs0), None);
}

/// Every single-stream HT MCS (IEEE 802.11-2020 19.5, MCS 0-7) with the
/// normal (800 ns) and the short (400 ns) guard interval against the
/// register model's `PLCP1%s.RATE` names, and the MCS index of HT-SIG and of
/// the HT40 length word.
#[test]
fn every_ht_mcs_and_guard_interval_selects_the_models_ht_rate() {
    use crate::registers::{data_length::Ht40Mcs, ht_signal::Mcs};
    let table = [
        (
            MacHtMcs::Mcs0,
            PlcpRate::HtLongMcs0,
            PlcpRate::HtShortMcs0,
            Mcs::Mcs0,
            Ht40Mcs::Mcs0,
        ),
        (
            MacHtMcs::Mcs1,
            PlcpRate::HtLongMcs1,
            PlcpRate::HtShortMcs1,
            Mcs::Mcs1,
            Ht40Mcs::Mcs1,
        ),
        (
            MacHtMcs::Mcs2,
            PlcpRate::HtLongMcs2,
            PlcpRate::HtShortMcs2,
            Mcs::Mcs2,
            Ht40Mcs::Mcs2,
        ),
        (
            MacHtMcs::Mcs3,
            PlcpRate::HtLongMcs3,
            PlcpRate::HtShortMcs3,
            Mcs::Mcs3,
            Ht40Mcs::Mcs3,
        ),
        (
            MacHtMcs::Mcs4,
            PlcpRate::HtLongMcs4,
            PlcpRate::HtShortMcs4,
            Mcs::Mcs4,
            Ht40Mcs::Mcs4,
        ),
        (
            MacHtMcs::Mcs5,
            PlcpRate::HtLongMcs5,
            PlcpRate::HtShortMcs5,
            Mcs::Mcs5,
            Ht40Mcs::Mcs5,
        ),
        (
            MacHtMcs::Mcs6,
            PlcpRate::HtLongMcs6,
            PlcpRate::HtShortMcs6,
            Mcs::Mcs6,
            Ht40Mcs::Mcs6,
        ),
        (
            MacHtMcs::Mcs7,
            PlcpRate::HtLongMcs7,
            PlcpRate::HtShortMcs7,
            Mcs::Mcs7,
            Ht40Mcs::Mcs7,
        ),
    ];
    for (mcs, normal, short, signal, ht40) in table {
        for channel_width in [HtChannelWidth::Mhz20, HtChannelWidth::Mhz40] {
            let rate = |guard_interval| MacHtRate {
                mcs,
                guard_interval,
                channel_width,
            };
            assert_eq!(rate(GuardInterval::Normal).plcp_rate(), normal, "{mcs:?}");
            assert_eq!(rate(GuardInterval::Short).plcp_rate(), short, "{mcs:?}");
        }
        assert_eq!(mcs.signal_mcs(), signal, "{mcs:?}");
        assert_eq!(mcs.ht40_mcs(), ht40, "{mcs:?}");
    }
}

/// Every HE SU MCS this backend sends (IEEE 802.11ax-2021 27.5, MCS 0-9)
/// against the register model's `PLCP1%s.RATE` names and HE-SIG-A's MCS,
/// whatever the guard interval, coding and DCM.
#[test]
fn every_he_mcs_selects_the_models_he_rate() {
    use crate::registers::he_su_signal_a1::{GiLtf, Mcs};
    let table = [
        (MacHeMcs::Mcs0, PlcpRate::HeMcs0, Mcs::Mcs0),
        (MacHeMcs::Mcs1, PlcpRate::HeMcs1, Mcs::Mcs1),
        (MacHeMcs::Mcs2, PlcpRate::HeMcs2, Mcs::Mcs2),
        (MacHeMcs::Mcs3, PlcpRate::HeMcs3, Mcs::Mcs3),
        (MacHeMcs::Mcs4, PlcpRate::HeMcs4, Mcs::Mcs4),
        (MacHeMcs::Mcs5, PlcpRate::HeMcs5, Mcs::Mcs5),
        (MacHeMcs::Mcs6, PlcpRate::HeMcs6, Mcs::Mcs6),
        (MacHeMcs::Mcs7, PlcpRate::HeMcs7, Mcs::Mcs7),
        (MacHeMcs::Mcs8, PlcpRate::HeMcs8, Mcs::Mcs8),
        (MacHeMcs::Mcs9, PlcpRate::HeMcs9, Mcs::Mcs9),
    ];
    for (mcs, plcp, signal) in table {
        for guard_interval_and_ltf in [
            GiLtf::OneLtf800ns,
            GiLtf::TwoLtf800ns,
            GiLtf::TwoLtf1600ns,
            GiLtf::FourLtf3200ns,
        ] {
            for fec_coding in [FecCoding::Bcc, FecCoding::Ldpc] {
                for dcm in [MacHeDcm::Off, MacHeDcm::On] {
                    let rate = MacHeRate {
                        mcs,
                        guard_interval_and_ltf,
                        fec_coding,
                        dcm,
                    };
                    assert_eq!(rate.plcp_rate(), plcp, "{mcs:?}");
                }
            }
        }
        assert_eq!(mcs.signal_mcs(), signal, "{mcs:?}");
    }
}

/// A TX queue's `PLCP1.BSSID_SELECT` holds its interface's selector, and its
/// `CONFIG.INTERFACE` the interface itself, for each of the four.
#[test]
fn a_tx_queue_of_each_interface_carries_its_selector() {
    for (interface, selector) in [
        (Interface::Station, 0),
        (Interface::AccessPoint, 1),
        (Interface::Context2, 2),
        (Interface::Context3, 3),
    ] {
        read(0, |mac| {
            let mut parameters = legacy_program().parameters;
            parameters.queue.interface = interface;
            let program = MacLegacyTxProgram::new(parameters);
            mac.start_chain_mac_tx(
                MacTxQueueIndex::constant::<0>(),
                head(),
                MacTxProgram::Legacy(program),
            );
            let bank = MacTxQueueIndex::constant::<0>().bank();
            let plcp1 = mac.tx_queue_vector.read_plcp1(bank);
            assert_eq!(plcp1.bssid_select().get(), selector, "{interface:?}");
            let config = mac.tx_queue_control.read_config(bank);
            assert_eq!(config.interface(), interface);
        });
    }
}

/// An HT publication carries its rate's guard interval and channel width
/// into HT-SIG, and the width into PLCP1, for each of the two values.
#[test]
fn an_ht_publication_carries_its_guard_interval_its_width_and_its_minimum() {
    for (guard_interval, channel_width, minimum, lane) in [
        (
            GuardInterval::Short,
            HtChannelWidth::Mhz40,
            U32::constant::<300>(),
            300,
        ),
        (
            GuardInterval::Normal,
            HtChannelWidth::Mhz20,
            U32::constant::<13>(),
            20,
        ),
    ] {
        let dma = head();
        let program = MacHtTxProgram::new(MacHtTxParameters {
            control: MacTxControlFrame {
                protection: MacTxProtection::None,
                rate: MacLegacyRate::Ofdm6M,
                power_primary: MacTxPowerCode::new(0x21),
                power_alternate: MacTxPowerCode::new(0x22),
            },
            rate: MacHtRate {
                mcs: MacHtMcs::Mcs7,
                guard_interval,
                channel_width,
            },
            format: MacHtTxFormat::SingleMpdu,
            length: MacHtLength::octets(NonZeroU16::new(1500).expect("not zero")),
            data_power_primary: MacTxPowerCode::new(0x31),
            data_power_alternate: MacTxPowerCode::new(0x32),
            minimum_mpdu_length: MacMinimumMpduLength::octets(minimum),
            txop: Txop::None,
            queue: queue_settings(),
        });
        // Every word reads ones before: each field is written, not kept.
        read(u32::MAX, |mac| {
            mac.program_ht_mac_tx_ppdu(MacTxQueueIndex::constant::<0>(), dma, program);
            let bank = MacTxQueueIndex::constant::<0>().bank();
            let vectors = &mac.tx_queue_vector;
            let signal = vectors.read_ht_signal(bank);
            assert_eq!(signal.short_gi(), guard_interval);
            assert_eq!(signal.cbw40(), channel_width);
            assert_eq!(signal.fec_coding(), FecCoding::Bcc);
            assert_eq!(
                signal.not_sounding(),
                crate::registers::ht_signal::NotSounding::NotSounding
            );
            assert_eq!(vectors.read_plcp1(bank).cbw40(), channel_width);
            // The three lanes alike, never below the vendor's least.
            let lanes = mac.tx_queue_control.read_protection(bank);
            assert_eq!(
                [
                    lanes.minimum_mpdu_length_cbw20().get(),
                    lanes.minimum_mpdu_length_cbw40().get(),
                    lanes.minimum_mpdu_length_cbw80().get(),
                ],
                [lane; 3]
            );
        });
    }
}

/// An HE SU publication carries HE-SIG-A1's format and direction and the
/// rate's and the program's fields into A1 and A2, for two sets of values.
#[test]
fn an_he_su_publication_carries_its_signal_a_fields() {
    use crate::registers::{he_su_signal_a1, he_su_signal_a1::GiLtf};
    for (mcs, signal_mcs, fec_coding, dcm, gi_ltf, format, count, bss_color, spatial_reuse) in [
        (
            MacHeMcs::Mcs9,
            he_su_signal_a1::Mcs::Mcs9,
            FecCoding::Bcc,
            MacHeDcm::Off,
            GiLtf::OneLtf800ns,
            MacHeTxFormat::Smpdu,
            1,
            U32::constant::<0x2a>(),
            U32::constant::<0x5>(),
        ),
        (
            MacHeMcs::Mcs0,
            he_su_signal_a1::Mcs::Mcs0,
            FecCoding::Ldpc,
            MacHeDcm::On,
            GiLtf::FourLtf3200ns,
            MacHeTxFormat::Ampdu(MacTxDescriptorCount::of_head_and(
                Length::<31>::constant::<3>(),
            )),
            4,
            U32::constant::<0x15>(),
            U32::constant::<0xa>(),
        ),
    ] {
        let dma = head();
        let program = MacHeTxProgram::new(MacHeTxParameters {
            control: MacTxControlFrame {
                protection: MacTxProtection::None,
                rate: MacLegacyRate::Ofdm6M,
                power_primary: MacTxPowerCode::new(0x21),
                power_alternate: MacTxPowerCode::new(0x22),
            },
            rate: MacHeRate {
                mcs,
                guard_interval_and_ltf: gi_ltf,
                fec_coding,
                dcm,
            },
            format,
            apep_length: MacHeApepLength::octets(NonZeroU16::new(1000).expect("not zero")),
            bss_color: MacHeBssColor::from_bits(bss_color),
            spatial_reuse: MacHeSpatialReuse::code(spatial_reuse),
            software_he_control: None,
            data_power_primary: MacTxPowerCode::new(0x31),
            data_power_alternate: MacTxPowerCode::new(0x32),
            minimum_mpdu_length: MacMinimumMpduLength::octets(U32::ZERO),
            queue: queue_settings(),
        });
        // Every word reads ones before: each field is written, not kept.
        read(u32::MAX, |mac| {
            mac.program_he_mac_tx_ppdu(MacTxQueueIndex::constant::<0>(), dma, program);
            let bank = MacTxQueueIndex::constant::<0>().bank();
            let vectors = &mac.tx_queue_vector;
            let a1 = vectors.read_he_su_signal_a1(bank);
            assert_eq!(a1.format(), he_su_signal_a1::Format::HeSu);
            assert_eq!(a1.uplink(), he_su_signal_a1::Uplink::Uplink);
            assert_eq!(a1.mcs(), signal_mcs.into());
            assert_eq!(a1.dcm(), matches!(dcm, MacHeDcm::On));
            assert_eq!(a1.bss_color(), bss_color);
            assert_eq!(a1.spatial_reuse(), spatial_reuse);
            assert_eq!(a1.bandwidth(), he_su_signal_a1::Bandwidth::Mhz20.into());
            assert_eq!(a1.gi_ltf(), gi_ltf);
            assert_eq!(
                a1.nsts_and_midamble_periodicity(),
                he_su_signal_a1::NstsAndMidamblePeriodicity::OneStreamNoMidamble.into()
            );
            let a2 = vectors.read_he_su_signal_a2_length(bank);
            assert_eq!(a2.fec_coding(), fec_coding);
            assert_eq!(a2.apep_length(), 1000);
            assert_eq!(
                a2.ampdu_length_valid(),
                matches!(format, MacHeTxFormat::Ampdu(_))
            );
            let counts = vectors.read_ht_descriptor_counts(bank);
            assert_eq!(counts.descriptor_count_a().get(), count);
            assert_eq!(counts.descriptor_count_b().get(), count);
            assert_eq!(counts.descriptor_count_a_copy().get(), count);
        });
    }
}

#[test]
fn a_completion_status_is_a_model_name_or_the_bits_the_vendor_asserts_on() {
    let named = [
        (0, TxCompletionStatus::Success),
        (1, TxCompletionStatus::RtsError),
        (2, TxCompletionStatus::CtsTimeout),
        (4, TxCompletionStatus::TxError),
        (5, TxCompletionStatus::AckTimeout),
    ];
    for code in 0..16_u32 {
        let bits = U32::<4>::new(code).expect("every code below 16 fits four bits");
        let status = MacTxCompletionStatus::observed(bits);
        match named.iter().find(|(value, _)| *value == code) {
            Some((_, name)) => assert_eq!(status, MacTxCompletionStatus::Named(*name), "{code}"),
            None => assert_eq!(status, MacTxCompletionStatus::Unnamed(bits), "{code}"),
        }
        assert_eq!(status.bits(), bits, "{code}");
    }
}

/// Each format's rate has its own entry, whatever its five-bit code is: HT
/// MCS 7's is one with either guard interval, and no rate past the DSSS and
/// CCK ones has an entry of theirs.
#[test]
fn a_rate_reads_its_own_entry_and_not_its_codes() {
    use crate::mac::{TxPowerPair, TxPowerTable};
    let table = TxPowerTable::new(core::array::from_fn(|at| TxPowerPair {
        primary: at as i8,
        alternate: -(at as i8),
    }));
    let ht = |mcs, guard_interval| {
        let rate = MacHtRate {
            mcs,
            guard_interval,
            channel_width: HtChannelWidth::Mhz20,
        };
        table.at(rate.power_entry()).primary
    };
    let he = |mcs| {
        let rate = MacHeRate {
            mcs,
            guard_interval_and_ltf: GiLtf::TwoLtf800ns,
            fec_coding: FecCoding::Bcc,
            dcm: MacHeDcm::Off,
        };
        table.at(rate.power_entry()).primary
    };
    let legacy = |rate: MacLegacyRate| table.at(rate.power_entry());
    for guard_interval in [GuardInterval::Normal, GuardInterval::Short] {
        assert_eq!(ht(MacHtMcs::Mcs0, guard_interval), 16);
        assert_eq!(ht(MacHtMcs::Mcs5, guard_interval), 21);
        assert_eq!(ht(MacHtMcs::Mcs6, guard_interval), 22);
        assert_eq!(ht(MacHtMcs::Mcs7, guard_interval), 23);
    }
    assert_eq!(he(MacHeMcs::Mcs0), 16);
    assert_eq!(he(MacHeMcs::Mcs6), 22);
    assert_eq!(he(MacHeMcs::Mcs9), 25);
    // Every non-HT rate's entry is at its code.
    for code in 0..32 {
        let code = oer_portable_values_bounded::bits::U32::<5>::new(code).expect("five bits");
        if let Some(rate) = MacLegacyRate::from_code(code) {
            assert_eq!(u32::from(legacy(rate).primary.unsigned_abs()), code.get());
        }
    }
    assert_eq!(legacy(MacLegacyRate::Dsss1M).primary, 0);
    assert_eq!(
        legacy(MacLegacyRate::Cck11M(MacDsssPreamble::Short)).primary,
        7
    );
    assert_eq!(
        legacy(MacLegacyRate::Ofdm9M),
        TxPowerPair {
            primary: 15,
            alternate: -15
        }
    );
}
