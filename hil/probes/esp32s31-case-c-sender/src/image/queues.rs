//! The MAC's transmit queues one by one: what stands behind
//! banks 4 to 7. Their words read as they lie ([`words`]), and frames sent
//! on them alone or against another queue ([`Frames::run`]), beside queues 0
//! to 3, which the HAL programs and starts.
//!
//! Queues 4 to 7 have no operation in the HAL, so the probe writes their
//! words itself, by the register model's fields and in the order
//! `start_chain_mac_tx` writes queue 0's. The model says of every such field
//! that it is inferred.
//!
//! The probe's frames lie in two buffers of its own. The port's device
//! holds nothing on any queue while a run goes: every frame of the image is
//! awaited where it is sent.
use super::transmit::{ProbeRequest, Sender};
use super::{Duration, Failure, Timer, service, wait_micros};
use crate::lanes::{AtStop, Ended, Interrupt, Lane, Status, count, first};
use core::mem::MaybeUninit;
use oer_portable_memory_dma::DmaRef;
use oer_portable_memory_placement::Occupied;
use oer_portable_time_contracts_settle::{Settle, SettleCounter, hold};
use oer_portable_values_bounded::bits::{U16, U32};
use oer_portable_values_bounded::{Index, Length};
use oer_soc_espressif_esp32s31_hal::layouts::WifiTxDmaDescriptor;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::OpenMac;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::transmit::{
    TxInstallation, TxMic, TxPlace, TxPublication, TxRoom,
};
use oer_soc_espressif_esp32s31_hal::types::{
    MAC_TX_ABORT_SETTLE, MacAifsn, MacBackoff, MacInterface, MacKeyEntryIndex, MacLegacyLength,
    MacLegacyRate, MacLegacyTxParameters, MacLegacyTxProgram, MacLegacyTxResponse, MacPti,
    MacTxControlFrame, MacTxKey, MacTxPowerCode, MacTxPowerTable, MacTxProgram, MacTxProtection,
    MacTxPtiCount, MacTxQueueIndex, MacTxQueueSettings, MacTxTimeout,
};
use oer_soc_espressif_esp32s31_pac::wifi_mac;
use service::{BankWords, EndWords, LaneEnds, Order, QueueRan, QueueRun, SharedWords};

/// A frame's octets, without its FCS.
const OCTETS: usize = 100;
/// Its PSDU's: with the FCS.
const PSDU: u32 = OCTETS as u32 + 4;
/// The time a frame has to leave, in TU: longer than [`BOUND_MICROS`].
const LIFETIME_TU: u16 = 40;
/// How long a frame's end is awaited: a frame of [`OCTETS`] takes about
/// 0.2 ms at 6 Mb/s, and another station's traffic kept two frames of a
/// hundred past 5 ms.
const BOUND_MICROS: u64 = 25_000;
/// How often its end is looked for: far less than a frame's time on the
/// air, so that two ends one after the other are told apart.
const POLL_MICROS: u64 = 20;

/// The failures' phase of a run; its step is the index.
const PHASE: u32 = 38;

type Installation = TxInstallation<2, OCTETS>;

oer_soc_espressif_esp32s31_hal::dma_static! {
    static PLACE: TxPlace<2, OCTETS> = zeroed in block "case_c_sender_queues";
}
static INSTALLATION: static_cell::StaticCell<MaybeUninit<Installation>> =
    static_cell::StaticCell::new();

/// The MAC's transmit words, all eight queues'.
struct Blocks {
    common: wifi_mac::WifiMacTxCommon,
    control: wifi_mac::WifiMacTxQueueControl,
    vector: wifi_mac::WifiMacTxQueueVector,
    completion: wifi_mac::WifiMacTxCompletion,
    high: wifi_mac::WifiMacTxHighQueues,
    /// `BANK_CONTROL%s`: queues 4 to 7's `LENGTH_CONTROL`.
    antenna: wifi_mac::WifiMacAntennaInit,
    /// `QUEUE_CONTROL%s`.
    suffix: wifi_mac::WifiMacHeInitSuffix,
    /// `TX_QUEUE_INFORMATION_Q0` to `_Q7`.
    information: wifi_mac::WifiMacBlockAck,
    events: wifi_mac::WifiMacInterruptEvents,
}

/// Where a queue's bank lies in the model's arrays.
#[derive(Clone, Copy)]
enum Bank {
    /// Queues 0 to 3: element `3 - queue`.
    Low(MacTxQueueIndex, Index<4>),
    /// Queues 4 to 7: element `7 - queue`.
    High(Index<4>),
}

fn bank(queue: Index<8>) -> Bank {
    match queue.get() {
        0 => Bank::Low(MacTxQueueIndex::Zero, Index::constant::<3>()),
        1 => Bank::Low(MacTxQueueIndex::One, Index::constant::<2>()),
        2 => Bank::Low(MacTxQueueIndex::Two, Index::constant::<1>()),
        3 => Bank::Low(MacTxQueueIndex::Three, Index::constant::<0>()),
        4 => Bank::High(Index::constant::<3>()),
        5 => Bank::High(Index::constant::<2>()),
        6 => Bank::High(Index::constant::<1>()),
        // An index of eight is at most seven.
        _ => Bank::High(Index::constant::<0>()),
    }
}

/// The element of `queue` in the eight `QUEUE_CONTROL` words.
fn queue_control(queue: Index<8>) -> Index<8> {
    match queue.get() {
        0 => Index::constant::<7>(),
        1 => Index::constant::<6>(),
        2 => Index::constant::<5>(),
        3 => Index::constant::<4>(),
        4 => Index::constant::<3>(),
        5 => Index::constant::<2>(),
        6 => Index::constant::<1>(),
        _ => Index::constant::<0>(),
    }
}

/// What the shared words say of one queue.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Risen {
    Completion,
    Collision,
    Timeout,
    Nothing,
}

/// Whether the channel is held busy for the MAC.
#[derive(Clone, Copy)]
enum Channel {
    Held,
    Released,
}

impl Blocks {
    /// The words, for one command of the host's.
    fn open() -> Self {
        #[expect(
            unsafe_code,
            reason = "the HAL reaches no word of queues 4 to 7; the shared words beside them are read and acknowledged here for the same frames"
        )]
        #[expect(
            clippy::disallowed_methods,
            reason = "the HAL reaches no word of queues 4 to 7; the shared words beside them are read and acknowledged here for the same frames"
        )]
        // SAFETY: the words are the HAL's own parts of the Wi-Fi MAC, open
        // and clocked while the radio is up. The probe reaches them on the
        // radio level's one task, which alone holds the HAL's handle, and
        // between that handle's operations, never inside one; no line routes
        // the sender's MAC source, so no handler reaches them. The parts
        // live for one command. Each access is a volatile one at a fixed
        // address with no reference to memory; what a descriptor's address
        // names is this module's own installation, which a stop or an end
        // takes back before it is written again.
        let ((common, control, vector, completion), (high, antenna, suffix, information, events)) = unsafe {
            oer_portable_machine_mmio::assume_owned::<(
                (
                    wifi_mac::WifiMacTxCommonClaim,
                    wifi_mac::WifiMacTxQueueControlClaim,
                    wifi_mac::WifiMacTxQueueVectorClaim,
                    wifi_mac::WifiMacTxCompletionClaim,
                ),
                (
                    wifi_mac::WifiMacTxHighQueuesClaim,
                    wifi_mac::WifiMacAntennaInitClaim,
                    wifi_mac::WifiMacHeInitSuffixClaim,
                    wifi_mac::WifiMacBlockAckClaim,
                    wifi_mac::WifiMacInterruptEventsClaim,
                ),
            )>()
        };
        Self {
            common: wifi_mac::WifiMacTxCommon::new(common),
            control: wifi_mac::WifiMacTxQueueControl::new(control),
            vector: wifi_mac::WifiMacTxQueueVector::new(vector),
            completion: wifi_mac::WifiMacTxCompletion::new(completion),
            high: wifi_mac::WifiMacTxHighQueues::new(high),
            antenna: wifi_mac::WifiMacAntennaInit::new(antenna),
            suffix: wifi_mac::WifiMacHeInitSuffix::new(suffix),
            information: wifi_mac::WifiMacBlockAck::new(information),
            events: wifi_mac::WifiMacInterruptEvents::new(events),
        }
    }

    /// The words `queue`'s transmission ends in, as they lie.
    fn end(&self, queue: Index<8>) -> EndWords {
        let results = &self.information;
        let information = match queue.get() {
            0 => results.read_tx_queue_information_q0().record_word(),
            1 => results.read_tx_queue_information_q1().record_word(),
            2 => results.read_tx_queue_information_q2().record_word(),
            3 => results.read_tx_queue_information_q3().record_word(),
            4 => results.read_tx_queue_information_q4().record_word(),
            5 => results.read_tx_queue_information_q5().record_word(),
            6 => results.read_tx_queue_information_q6().record_word(),
            _ => results.read_tx_queue_information_q7().record_word(),
        };
        let (primary, alternate) = match bank(queue) {
            Bank::Low(_, at) => (
                self.completion.read_primary(at).record_word(),
                self.completion.read_alternate(at).record_word(),
            ),
            Bank::High(at) => (
                self.high.read_tx_queues_7_4_primary(at).record_word(),
                self.high.read_tx_queues_7_4_alternate(at).record_word(),
            ),
        };
        EndWords {
            information,
            primary,
            alternate,
        }
    }

    /// What the status and detail of `queue`'s completion say.
    fn status(&self, queue: Index<8>) -> Status {
        let (status, detail) = match bank(queue) {
            Bank::Low(_, at) => {
                let primary = self.completion.read_primary(at);
                (primary.status(), primary.detail())
            }
            Bank::High(at) => {
                let primary = self.high.read_tx_queues_7_4_primary(at);
                (primary.status(), primary.detail())
            }
        };
        if status.get() == 0 && detail == 0 {
            Status::Sent
        } else {
            Status::Other
        }
    }

    /// `queue`'s bank, as it lies.
    fn words(&self, queue: Index<8>) -> BankWords {
        let queue_control = self
            .suffix
            .read_queue_control(queue_control(queue))
            .record_word();
        let end = self.end(queue);
        match bank(queue) {
            Bank::Low(_, at) => BankWords {
                protection: self.control.read_protection(at).record_word(),
                queue_control,
                config: self.control.read_config(at).record_word(),
                control: self.control.read_control_n(at).record_word(),
                plcp1: self.vector.read_plcp1(at).record_word(),
                pti: self.vector.read_pti(at).record_word(),
                power: self.vector.read_power(at).record_word(),
                length_control: self.vector.read_length_control(at).record_word(),
                end,
            },
            Bank::High(at) => BankWords {
                protection: self.high.read_tx_queues_7_4_protection(at).record_word(),
                queue_control,
                config: self.high.read_tx_queues_7_4_config(at).record_word(),
                control: self.high.read_tx_queues_7_4_control(at).record_word(),
                plcp1: self.high.read_tx_queues_7_4_plcp1(at).record_word(),
                pti: self.high.read_tx_queues_7_4_pti(at).record_word(),
                power: self.high.read_tx_queues_7_4_power(at).record_word(),
                length_control: self.antenna.read_bank_control(at).record_word(),
                end,
            },
        }
    }

    /// The first of the three events that rose on `queue`: a completion,
    /// a collision, a timeout.
    fn risen(&self, queue: Index<8>) -> Risen {
        let complete = self.common.read_complete_state();
        let state = self.common.read_queue_state();
        let high = |bits: U32<4>, at: u32| bits.get().wrapping_shr(at) & 1 != 0;
        let (completion, collision, timeout) = match queue.get() {
            0 => (
                complete.queue_0(),
                state.collision_queue_0(),
                state.timeout_queue_0(),
            ),
            1 => (
                complete.queue_1(),
                state.collision_queue_1(),
                state.timeout_queue_1(),
            ),
            2 => (
                complete.queue_2(),
                state.collision_queue_2(),
                state.timeout_queue_2(),
            ),
            3 => (
                complete.queue_3(),
                state.collision_queue_3(),
                state.timeout_queue_3(),
            ),
            4 => (
                complete.queue_4(),
                high(state.bits_4_7_opaque(), 0),
                high(state.bits_20_23_opaque(), 0),
            ),
            5 => (
                complete.queue_5(),
                high(state.bits_4_7_opaque(), 1),
                high(state.bits_20_23_opaque(), 1),
            ),
            6 => (
                complete.queue_6(),
                high(state.bits_4_7_opaque(), 2),
                high(state.bits_20_23_opaque(), 2),
            ),
            _ => (
                complete.queue_7(),
                high(state.bits_4_7_opaque(), 3),
                high(state.bits_20_23_opaque(), 3),
            ),
        };
        if completion {
            Risen::Completion
        } else if collision {
            Risen::Collision
        } else if timeout {
            Risen::Timeout
        } else {
            Risen::Nothing
        }
    }

    /// Acknowledge every event of `queue`: a bit that is down takes the
    /// write as nothing.
    fn acknowledge(&mut self, queue: Index<8>) {
        use wifi_mac::AcknowledgeMacTxCompletionConsumed as Consumed;
        let common = &mut self.common;
        let completion = match queue.get() {
            0 => {
                common.trigger_queue_state_clear_collision_queue_0();
                common.trigger_queue_state_clear_timeout_queue_0();
                Consumed::Queue0
            }
            1 => {
                common.trigger_queue_state_clear_collision_queue_1();
                common.trigger_queue_state_clear_timeout_queue_1();
                Consumed::Queue1
            }
            2 => {
                common.trigger_queue_state_clear_collision_queue_2();
                common.trigger_queue_state_clear_timeout_queue_2();
                Consumed::Queue2
            }
            3 => {
                common.trigger_queue_state_clear_collision_queue_3();
                common.trigger_queue_state_clear_timeout_queue_3();
                Consumed::Queue3
            }
            4 => {
                common.trigger_queue_state_clear_bits_4_15_opaque(U32::constant::<1>());
                common.trigger_queue_state_clear_bits_20_31_opaque(U32::constant::<1>());
                Consumed::Queue4
            }
            5 => {
                common.trigger_queue_state_clear_bits_4_15_opaque(U32::constant::<2>());
                common.trigger_queue_state_clear_bits_20_31_opaque(U32::constant::<2>());
                Consumed::Queue5
            }
            6 => {
                common.trigger_queue_state_clear_bits_4_15_opaque(U32::constant::<4>());
                common.trigger_queue_state_clear_bits_20_31_opaque(U32::constant::<4>());
                Consumed::Queue6
            }
            _ => {
                common.trigger_queue_state_clear_bits_4_15_opaque(U32::constant::<8>());
                common.trigger_queue_state_clear_bits_20_31_opaque(U32::constant::<8>());
                Consumed::Queue7
            }
        };
        let sampled = common.sample_acknowledge_mac_tx_completion();
        common.acknowledge_acknowledge_mac_tx_completion(sampled, Some(completion));
        oer_portable_machine_riscv::fence();
    }

    /// The MAC's completion interrupt: whether it rose since the last call,
    /// its sample acknowledged. The bank's enable is published at the
    /// bring-up, so its status holds the cause, which no line carries.
    fn interrupt(&mut self) -> Interrupt {
        let sample = self.events.sample_mac_interrupt();
        let risen = if sample.tx_complete() {
            Interrupt::Risen
        } else {
            Interrupt::Silent
        };
        self.events.acknowledge_mac_interrupt(sample);
        oer_portable_machine_riscv::fence();
        risen
    }

    /// Hold the channel busy for the MAC, or release it, as the vendor's
    /// `lmacStopTransmit` does around a queue's stop.
    fn channel(&mut self, channel: Channel) {
        let force = match channel {
            Channel::Held => U32::constant::<3>(),
            Channel::Released => U32::constant::<0>(),
        };
        self.common.modify_cca_control(|w| {
            w.set_force(force);
        });
        oer_portable_machine_riscv::fence();
    }

    /// Take `queue`'s chain back after its completion: VALID and ENABLE
    /// cleared.
    fn disable(&mut self, queue: Index<8>) {
        match bank(queue) {
            Bank::Low(_, at) => self.control.modify_control_n(at, |w| {
                w.clear_valid().clear_enable();
            }),
            Bank::High(at) => self.high.modify_tx_queues_7_4_control(at, |w| {
                w.clear_valid().clear_enable();
            }),
        }
        oer_portable_machine_riscv::fence();
    }

    /// Stop `queue`, whose frame did not complete, as the HAL's
    /// `abort_mac_tx` stops a queue: the channel held, the settle, VALID
    /// sampled and cleared, the channel released, the queue disabled, its
    /// events acknowledged.
    fn stop(&mut self, queue: Index<8>, counter: &impl SettleCounter) -> AtStop {
        self.channel(Channel::Held);
        hold(Settle::new(MAC_TX_ABORT_SETTLE, counter));
        let valid = match bank(queue) {
            Bank::Low(_, at) => {
                let valid = self.control.read_control_n(at).valid();
                self.control.modify_control_n(at, |w| {
                    w.clear_valid();
                });
                valid
            }
            Bank::High(at) => {
                let valid = self.high.read_tx_queues_7_4_control(at).valid();
                self.high.modify_tx_queues_7_4_control(at, |w| {
                    w.clear_valid();
                });
                valid
            }
        };
        self.channel(Channel::Released);
        self.disable(queue);
        self.acknowledge(queue);
        if valid { AtStop::Valid } else { AtStop::Clear }
    }

    /// Program bank `at` of queues 4 to 7 for the chain at `head` and start
    /// it: the words `start_chain_mac_tx` writes for a legacy PPDU, in its
    /// order, each field queue 0's value.
    fn start_high(
        &mut self,
        lane: &Lane,
        at: Index<4>,
        head: DmaRef<WifiTxDmaDescriptor>,
        powers: &MacTxPowerTable,
        interface: MacInterface,
    ) {
        let power = powers.at(RATE.power_entry());
        let high = &mut self.high;
        high.modify_tx_queues_7_4_config(at, |w| {
            w.set_timeout(U32::constant::<{ LIFETIME_TU as u32 }>());
        });
        high.modify_tx_queues_7_4_control(at, |w| {
            w.set_descriptor_address_low(head)
                .set_bits_20_21_opaque(U32::constant::<2>())
                .set_bit_22_opaque()
                .clear_bit_23_opaque()
                // No response.
                .set_plcp_format(U32::constant::<0>())
                .set_bits_27_29_opaque(U32::constant::<0>())
                .clear_valid()
                .clear_enable();
        });
        high.modify_tx_queues_7_4_protection(at, |w| {
            w.clear_software_rts();
        });
        high.modify_tx_queues_7_4_plcp1(at, |w| {
            w.set_legacy_signal(U32::constant::<PSDU>())
                .set_rate(RATE.plcp_rate().bits())
                .set_key_entry_index(U32::constant::<0>())
                .set_bssid_select(U32::constant::<0>())
                // A legacy PPDU.
                .set_vector_format(U32::constant::<0>())
                .clear_high_control_28()
                .clear_cbw40()
                .set_high_control_31_30(U32::constant::<0>());
        });
        self.suffix
            .modify_queue_control(queue_control(lane.queue), |w| {
                w.clear_trigger_based_enable();
            });
        high.modify_tx_queues_7_4_pti(at, |w| {
            w.clear_txop();
        });
        self.antenna.modify_bank_control(at, |w| {
            w.set_bits_0_1_opaque(U32::constant::<0>())
                .set_bit_2_opaque()
                .clear_bit_3_opaque()
                .clear_bit_4_opaque()
                .clear_bit_5_opaque()
                .set_rts_rate(RTS_RATE)
                .set_bits_14_21_opaque(0)
                .set_ht20_eof_count(U32::constant::<1>())
                .set_ht20_txop_count(U32::constant::<0>())
                .set_txop_list_select(U32::constant::<0>())
                .set_bits_30_31_opaque(U32::constant::<0>());
        });
        high.modify_tx_queues_7_4_power(at, |w| {
            let [primary] = power.primary.to_le_bytes();
            let [alternate] = power.alternate.to_le_bytes();
            w.set_data_primary(primary)
                .set_data_alternate(0)
                .set_rts_primary(primary)
                .set_rts_alternate(alternate);
        });
        high.modify_tx_queues_7_4_config(at, |w| {
            w.set_scheduler_priority(U32::constant::<1>());
        });
        high.modify_tx_queues_7_4_pti(at, |w| {
            w.set_pti_0(U32::constant::<1>())
                .set_pti_1(U32::constant::<1>())
                .set_pti_2(U32::constant::<1>())
                .set_pti_3(U32::constant::<1>())
                .set_count(U32::constant::<1>());
        });
        high.modify_tx_queues_7_4_config(at, |w| {
            w.set_aifsn(U32::field::<0>(u32::from(lane.aifsn.get())))
                .set_contention_window(U32::field::<0>(u32::from(lane.backoff.get())))
                .set_interface(match interface {
                    MacInterface::AccessPoint => U32::constant::<1>(),
                    _ => U32::constant::<0>(),
                });
        });
        high.modify_tx_queues_7_4_protection(at, |w| {
            w.clear_software_cts().clear_software_rts();
        });
        oer_portable_machine_riscv::fence();
        high.modify_tx_queues_7_4_control(at, |w| {
            w.set_valid().set_enable();
        });
        oer_portable_machine_riscv::fence();
    }
}

/// Every frame's rate, and the control frame's beside it.
const RATE: MacLegacyRate = MacLegacyRate::Ofdm6M;
/// [`RATE`]'s code in the eight bits of the control frame's rate.
const RTS_RATE: u8 = RATE.rts_rate().bits().get().to_le_bytes()[0];

/// The HAL's program of queues 0 to 3 for `lane`: the device's settings of a
/// frame that solicits nothing.
fn program(
    lane: &Lane,
    psdu: oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::transmit::TxPsdu<OCTETS>,
    powers: &MacTxPowerTable,
    interface: MacInterface,
) -> MacTxProgram {
    let power = powers.at(RATE.power_entry());
    MacTxProgram::Legacy(MacLegacyTxProgram::new(MacLegacyTxParameters {
        control: MacTxControlFrame {
            protection: MacTxProtection::None,
            rate: RATE,
            power_primary: MacTxPowerCode::of_index(power.primary),
            power_alternate: MacTxPowerCode::of_index(power.alternate),
        },
        rate: RATE,
        length: MacLegacyLength::of_psdu(psdu),
        data_power: MacTxPowerCode::of_index(power.primary),
        response: MacLegacyTxResponse::None,
        queue: MacTxQueueSettings {
            timeout: MacTxTimeout::time_units(U16::<12>::constant::<LIFETIME_TU>()),
            scheduler_priority: MacPti::from_bits(U32::constant::<1>()),
            packet_priority: MacPti::from_bits(U32::constant::<1>()),
            priority_count: MacTxPtiCount::from_bits(U32::constant::<1>()),
            aifsn: MacAifsn::slots(lane.aifsn),
            backoff: MacBackoff::slots(lane.backoff),
            interface,
            key: MacTxKey::entry(MacKeyEntryIndex::ZERO),
        },
    }))
}

/// A trial's beacon of `bssid` marked `mark` (IEEE Std 802.11-2020, 9.3.3.2):
/// the caller's value in its Timestamp, an interval of 100 TU, the probes'
/// SSID, 6 Mb/s, and a Vendor Specific element of the mark repeated.
fn beacon(bssid: [u8; 6], mark: u16) -> [u8; OCTETS] {
    let ssid = service::PROBE_SSID;
    let mark_octets = mark.to_le_bytes();
    let [low, high] = mark.wrapping_shl(4).to_le_bytes();
    let rates = 38 + ssid.len();
    core::array::from_fn(|at| match at {
        0 => 0x80,
        4..=9 => 0xff,
        10..=15 => bssid.get(at.wrapping_sub(10)).copied().unwrap_or(0),
        16..=21 => bssid.get(at.wrapping_sub(16)).copied().unwrap_or(0),
        22 => low,
        23 => high,
        24..=31 => service::caller_stamp(mark)
            .to_le_bytes()
            .get(at.wrapping_sub(24))
            .copied()
            .unwrap_or(0),
        32 => 100,
        34 => 1,
        37 => u8::try_from(ssid.len()).unwrap_or(0),
        _ if at >= 38 && at < rates => ssid.get(at.wrapping_sub(38)).copied().unwrap_or(0),
        _ if at == rates || at == rates + 1 => 1,
        _ if at == rates + 2 => 0x8c,
        _ if at == rates + 3 => 221,
        _ if at == rates + 4 => u8::try_from(OCTETS.wrapping_sub(rates + 5)).unwrap_or(0),
        _ if at >= service::BEACON_MARK_AT => mark_octets
            .get(at.wrapping_sub(service::BEACON_MARK_AT) % 2)
            .copied()
            .unwrap_or(0),
        _ => 0,
    })
}

/// The words of `queue` and the shared ones, read as they lie.
pub(super) fn words(queue: Index<8>) -> (BankWords, SharedWords) {
    let blocks = Blocks::open();
    (
        blocks.words(queue),
        SharedWords {
            queue_state: blocks.common.read_queue_state().record_word(),
            complete_state: blocks.common.read_complete_state().record_word(),
            interrupt: blocks.events.sample_mac_interrupt_raw().bits(),
        },
    )
}

/// The runs' frames: two buffers, one a lane.
pub(super) struct Frames {
    installation: Occupied<'static, Installation>,
    rooms: [TxRoom<2, OCTETS>; 2],
}

/// A lane of a run: its buffer, its counts and this repeat's end.
struct Running {
    lane: Lane,
    buffer: Index<2>,
    ends: LaneEnds,
    ended: Option<Ended>,
}

impl Frames {
    pub(super) fn claim() -> Result<Self, Failure> {
        let place = PLACE.take().ok_or((PHASE, 1))?;
        let into = INSTALLATION
            .try_init(MaybeUninit::uninit())
            .ok_or((PHASE, 2))?;
        let mut rooms = [None, None];
        let installation = Installation::claim(into, place, |room| {
            let buffer = room.buffer();
            *buffer.slot(&mut rooms) = Some(room);
        });
        let [Some(first), Some(second)] = rooms else {
            return Err((PHASE, 7));
        };
        Ok(Self {
            installation,
            rooms: [first, second],
        })
    }

    /// The frame of `running`'s lane laid and its queue started.
    fn publish(
        &mut self,
        blocks: &mut Blocks,
        access: &mut OpenMac,
        running: &Running,
        frame: impl Fn(usize) -> u8,
        powers: &MacTxPowerTable,
        interface: MacInterface,
    ) {
        let buffer = running.buffer;
        let room = buffer.slot(&mut self.rooms);
        for (offset, cell) in room.as_mut().iter_mut().enumerate() {
            *cell = frame(offset);
        }
        let whole = Length::constant::<OCTETS>();
        let psdu = self.installation.lay(room, TxMic::None, whole);
        self.installation.publish(buffer, TxPublication::default());
        self.installation.link(buffer, None);
        match bank(running.lane.queue) {
            Bank::Low(queue, _) => access.transmit().start_chain_tx(
                queue,
                &self.installation,
                buffer,
                program(&running.lane, psdu, powers, interface),
            ),
            Bank::High(at) => blocks.start_high(
                &running.lane,
                at,
                self.installation.head(buffer),
                powers,
                interface,
            ),
        }
    }

    /// The beacons `request` asks (a trial's): each published with the
    /// caller's value in its Timestamp, its end awaited, its times read of
    /// interface one's TSF.
    pub(super) async fn beacons(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        powers: &MacTxPowerTable,
        (bssid, request, queue): ([u8; 6], &service::BeaconRun, Index<8>),
    ) -> Result<service::BeaconRan, Failure> {
        let mut blocks = Blocks::open();
        let running = Running {
            lane: Lane {
                queue,
                aifsn: oer_portable_values_bounded::bits::U8::constant::<2>(),
                backoff: U16::constant::<0>(),
            },
            buffer: Index::constant::<0>(),
            ends: LaneEnds::default(),
            ended: None,
        };
        access.wifi_mac_hal().reset_and_start_access_point_tsf();
        let mut sent = heapless::Vec::new();
        for repeat in 0..request.repeats {
            let mark = request.mark.wrapping_add(repeat.into());
            let frame = beacon(bssid, mark);
            let tsf = |access: &mut OpenMac| access.wifi_mac_hal().access_point_tsf() as u32;
            let _stale = blocks.interrupt();
            if let service::Medium::Busy(_) = request.medium {
                blocks.channel(Channel::Held);
            }
            let before = tsf(access);
            self.publish(
                &mut blocks,
                access,
                &running,
                |at| frame.get(at).copied().unwrap_or(0),
                powers,
                MacInterface::AccessPoint,
            );
            let published = tsf(access);
            if let service::Medium::Busy(micros) = request.medium {
                wait_micros(timer, micros.into()).await;
                blocks.channel(Channel::Released);
            }
            let released = tsf(access);
            let bound = timer
                .now()
                .checked_add(Duration::from_micros(BOUND_MICROS))
                .ok_or((PHASE, 7))?;
            let end = loop {
                match blocks.risen(queue) {
                    Risen::Completion => {
                        blocks.disable(queue);
                        blocks.acknowledge(queue);
                        break 1;
                    }
                    Risen::Collision => {
                        let _stopped = blocks.stop(queue, timer);
                        break 2;
                    }
                    Risen::Timeout => {
                        let _stopped = blocks.stop(queue, timer);
                        break 3;
                    }
                    Risen::Nothing if timer.now() >= bound => {
                        let _stopped = blocks.stop(queue, timer);
                        break 4;
                    }
                    Risen::Nothing => wait_micros(timer, POLL_MICROS).await,
                }
            };
            let ended = tsf(access);
            let kept = self.rooms[usize::from(running.buffer.get() != 0)]
                .bytes()
                .mpdu
                .iter()
                .skip(24)
                .zip(service::caller_stamp(mark).to_le_bytes())
                .filter(|(is, was)| **is == *was)
                .count();
            let _full = sent.push(service::BeaconSent {
                before,
                published,
                released,
                ended,
                end,
                kept: u8::try_from(kept).unwrap_or(u8::MAX),
            });
            // Apart, and at no fixed phase of the receiver's.
            wait_micros(timer, 3_300).await;
        }
        access.wifi_mac_hal().stop_access_point_tsf();
        Ok(service::BeaconRan::Ran(sent))
    }

    /// The run `request` asks, its lanes `lanes`: each repeat's frames
    /// published, their ends awaited for [`BOUND_MICROS`], a queue without
    /// a completion stopped. After such a repeat the port sends one frame on
    /// queue 0: the run goes on only while that one goes.
    pub(super) async fn run(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        sender: &mut Sender<'_, '_>,
        station: [u8; 6],
        (request, lanes): (&QueueRun, (Lane, Option<Lane>)),
    ) -> Result<QueueRan, Failure> {
        let mut blocks = Blocks::open();
        let powers = sender.powers();
        let running = |lane, buffer| Running {
            lane,
            buffer,
            ends: LaneEnds::default(),
            ended: None,
        };
        let mut lane = running(lanes.0, Index::constant::<0>());
        let mut against = lanes.1.map(|lane| running(lane, Index::constant::<1>()));
        let mut published_first = Order::default();
        let mut published_second = Order::default();
        let mut hung = None;
        for repeat in 0..request.repeats {
            let _stale = blocks.interrupt();
            let frame = |of: &Running| {
                let queue = u8::try_from(of.lane.queue.get()).unwrap_or(u8::MAX);
                ProbeRequest::new(
                    station,
                    OCTETS - service::PROBE_LENGTH,
                    service::mark(queue, repeat),
                )
            };
            let lane_first = repeat % 2 == 0;
            match &against {
                None => {
                    let frame = frame(&lane);
                    self.publish(
                        &mut blocks,
                        access,
                        &lane,
                        |at| frame.octet(at),
                        powers,
                        MacInterface::Station,
                    );
                }
                Some(against) => {
                    blocks.channel(Channel::Held);
                    let (one, other) = if lane_first {
                        (&lane, against)
                    } else {
                        (against, &lane)
                    };
                    for running in [one, other] {
                        let frame = frame(running);
                        self.publish(
                            &mut blocks,
                            access,
                            running,
                            |at| frame.octet(at),
                            powers,
                            MacInterface::Station,
                        );
                    }
                    blocks.channel(Channel::Released);
                }
            }
            let began = timer.now();
            let bound = began
                .checked_add(Duration::from_micros(BOUND_MICROS))
                .ok_or((PHASE, 4))?;
            for poll in 0_u32.. {
                let now = timer.now();
                let micros = u32::try_from(now.saturating_duration_since(began).as_micros())
                    .unwrap_or(u32::MAX);
                let mut open = false;
                let mut interrupt = None;
                for running in core::iter::once(&mut lane).chain(&mut against) {
                    if running.ended.is_some() {
                        continue;
                    }
                    let queue = running.lane.queue;
                    running.ended = match blocks.risen(queue) {
                        Risen::Completion => {
                            let interrupt = *interrupt.get_or_insert_with(|| blocks.interrupt());
                            let words = blocks.end(queue);
                            let status = blocks.status(queue);
                            blocks.disable(queue);
                            blocks.acknowledge(queue);
                            Some(Ended::Completed {
                                poll,
                                micros,
                                interrupt,
                                status,
                                words,
                            })
                        }
                        Risen::Collision => Some(Ended::Collided(blocks.stop(queue, timer))),
                        Risen::Timeout => Some(Ended::TimedOut(blocks.stop(queue, timer))),
                        Risen::Nothing if now >= bound => {
                            Some(Ended::Silent(blocks.stop(queue, timer)))
                        }
                        Risen::Nothing => {
                            open = true;
                            None
                        }
                    };
                }
                if !open {
                    break;
                }
                wait_micros(timer, POLL_MICROS).await;
            }
            // Every lane ended: the loop above leaves no other way.
            let ended = lane.ended.take().ok_or((PHASE, 5))?;
            let mut whole = matches!(ended, Ended::Completed { .. });
            count(&mut lane.ends, &ended);
            if let Some(against) = &mut against {
                let other = against.ended.take().ok_or((PHASE, 6))?;
                whole &= matches!(other, Ended::Completed { .. });
                count(&mut against.ends, &other);
                let order = if lane_first {
                    &mut published_first
                } else {
                    &mut published_second
                };
                first(order, &ended, &other);
            }
            if !whole {
                let sent = sender.probe_request(access, station, 0, 0, timer).await;
                if !matches!(sent, Ok(service::FrameEnd::Sent)) {
                    hung = Some(repeat);
                    break;
                }
            }
        }
        Ok(QueueRan::Ran {
            lane: lane.ends,
            against: against.map(|against| against.ends),
            published_first,
            published_second,
            hung,
        })
    }
}
