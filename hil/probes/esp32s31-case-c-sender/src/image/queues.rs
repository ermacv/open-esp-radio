//! The MAC's transmit queues one by one: frames sent on banks 4 to 7
//! alone or against another queue ([`Frames::run`]), beside queues 0 to 3,
//! which the HAL programs and starts.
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
use oer_ip_espressif_wifi_mac_block::TxPowerTable;
use oer_ip_espressif_wifi_mac_block::registers as wifi_mac;
use oer_ip_espressif_wifi_mac_block::{
    MAC_TX_ABORT_SETTLE, MacAifsn, MacBackoff, MacKeyEntryIndex, MacLegacyLength, MacLegacyRate,
    MacLegacyTxParameters, MacLegacyTxProgram, MacLegacyTxResponse, MacTxControlFrame, MacTxKey,
    MacTxPowerCode, MacTxProgram, MacTxProtection, MacTxPtiCount, MacTxQueueIndex,
    MacTxQueueSettings, MacTxTimeout, Pti, TxMic,
};
use oer_portable_machine_mmio::Fence;
use oer_portable_memory_dma::{
    DmaRef,
    arena::{Arena, Brand},
};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_contracts_settle::{Settle, SettleCounter, hold};
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_bounded::{Index, Length};
use oer_soc_espressif_esp32s31_hal::layouts::{DmaWindow, WifiTxDmaDescriptor};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::OpenMac;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::longest_mpdu;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::transmit::{
    TxInstallation, TxPublication, TxRoom, TxTable,
};
use oer_soc_espressif_esp32s31_hal::types::MacInterface;
use service::{LaneEnds, Order, QueueRan, QueueRun};

/// A frame's octets, without its FCS: as many as its buffer holds.
const OCTETS: usize = longest_mpdu(QueuesTx::SIZE);
/// The octets of the frames' buffers.
const PLACE: usize = QueuesTx::COUNT * QueuesTx::SIZE;
/// Its PSDU's: with the FCS.
const PSDU: u32 = OCTETS as u32 + 4;
/// How long a frame's end is awaited: a frame of [`OCTETS`] takes about
/// 0.2 ms at 6 Mb/s, and another station's traffic kept two frames of a
/// hundred past 5 ms.
const BOUND_MICROS: u64 = 25_000;
/// How often its end is looked for: far less than a frame's time on the
/// air, so that two ends one after the other are told apart.
const POLL_MICROS: u64 = 20;

/// The failures' phase of a run; its step is the index.
const PHASE: u32 = 38;

type FrameRoom = TxRoom<QueuesTx, PLACE, OCTETS>;
type Installation = TxInstallation<QueuesTx, PLACE, 2, OCTETS>;

oer_portable_memory_dma::arena! {
    /// The frames' buffers, for frames of 100 octets.
    pub(super) QueuesTx: window DmaWindow, count 2, size 176, floor 56,
        placed by oer_soc_espressif_esp32s31_hal::dma_static
        in block "case_c_sender_queues", for super::OfQueues;
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static TABLE: TxTable<2> = zeroed in block "case_c_sender_queues_table", for super::OfQueuesTable;
}
static INSTALLATION: static_cell::StaticCell<MaybeUninit<Installation>> =
    static_cell::StaticCell::new();

/// Where the words lie.
type Mac = oer_portable_machine_mmio::At<oer_soc_espressif_esp32s31_pac::instances::WifiMac>;
/// One division's words there.
type Words<R> = oer_portable_machine_mmio::Block<Mac, R>;

/// The MAC's transmit words, all eight queues'.
struct Blocks {
    common: wifi_mac::TxCommon<Mac>,
    control: wifi_mac::TxQueueControl<Mac>,
    completion: wifi_mac::TxCompletion<Mac>,
    high: wifi_mac::TxHighQueues<Mac>,
    /// `BANK_CONTROL%s`: queues 4 to 7's `LENGTH_CONTROL`.
    antenna: wifi_mac::AntennaInit<Mac>,
    /// `QUEUE_CONTROL%s`.
    suffix: wifi_mac::HeInitSuffix<Mac>,
    events: wifi_mac::InterruptEvents<Mac>,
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
        let ((common, control, completion), (high, antenna, suffix, events)) = unsafe {
            oer_portable_machine_mmio::assume_owned::<(
                (
                    Words<wifi_mac::TxCommonWords>,
                    Words<wifi_mac::TxQueueControlWords>,
                    Words<wifi_mac::TxCompletionWords>,
                ),
                (
                    Words<wifi_mac::TxHighQueuesWords>,
                    Words<wifi_mac::AntennaInitWords>,
                    Words<wifi_mac::HeInitSuffixWords>,
                    Words<wifi_mac::InterruptEventsWords>,
                ),
            )>()
        };
        Self {
            common: wifi_mac::TxCommon::new(common),
            control: wifi_mac::TxQueueControl::new(control),
            completion: wifi_mac::TxCompletion::new(completion),
            high: wifi_mac::TxHighQueues::new(high),
            antenna: wifi_mac::AntennaInit::new(antenna),
            suffix: wifi_mac::HeInitSuffix::new(suffix),
            events: wifi_mac::InterruptEvents::new(events),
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

    /// MEASURE: the timeout's edge of `queue`, one of 0 to 3, whatever its collision bit says.
    fn edge(&self, queue: Index<8>) -> Risen {
        let state = self.common.read_queue_state();
        let timeout = match queue.get() {
            0 => state.timeout_queue_0(),
            1 => state.timeout_queue_1(),
            2 => state.timeout_queue_2(),
            3 => state.timeout_queue_3(),
            4 => state.bits_20_23_opaque().get() & 1 != 0,
            _ => false,
        };
        if timeout {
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
        common.order(Fence::All);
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
        self.events.order(Fence::All);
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
        self.common.order(Fence::All);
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
        self.control.order(Fence::All);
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
        powers: &TxPowerTable,
    ) {
        let power = powers.at(RATE.power_entry());
        let high = &mut self.high;
        high.modify_tx_queues_7_4_config(at, |w| {
            w.set_timeout(U32::field::<0>(u32::from(lane.lifetime.get())));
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
            w.set_scheduler_priority(U32::field::<0>(u32::from(lane.scheduler.get())));
        });
        high.modify_tx_queues_7_4_pti(at, |w| {
            let packet = U32::field::<0>(u32::from(lane.packet.get()));
            w.set_pti_0(packet)
                .set_pti_1(packet)
                .set_pti_2(packet)
                .set_pti_3(packet)
                .set_count(U32::constant::<1>());
        });
        high.modify_tx_queues_7_4_config(at, |w| {
            w.set_aifsn(U32::field::<0>(u32::from(lane.aifsn.get())))
                .set_contention_window(U32::field::<0>(u32::from(lane.backoff.get())))
                // The station's.
                .set_interface(U32::constant::<0>());
        });
        high.modify_tx_queues_7_4_protection(at, |w| {
            w.clear_software_cts().clear_software_rts();
        });
        high.order(Fence::All);
        high.modify_tx_queues_7_4_control(at, |w| {
            w.set_valid().set_enable();
        });
        high.order(Fence::All);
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
    psdu: oer_ip_espressif_wifi_mac_block::TxPsdu<OCTETS>,
    powers: &TxPowerTable,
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
            timeout: MacTxTimeout::time_units(lane.lifetime),
            scheduler_priority: Pti::from_bits(U32::field::<0>(u32::from(lane.scheduler.get()))),
            packet_priority: Pti::from_bits(U32::field::<0>(u32::from(lane.packet.get()))),
            priority_count: MacTxPtiCount::from_bits(U32::constant::<1>()),
            aifsn: MacAifsn::slots(lane.aifsn),
            backoff: MacBackoff::slots(lane.backoff),
            interface: MacInterface::Station,
            key: MacTxKey::entry(MacKeyEntryIndex::FIRST),
        },
    }))
}

/// The runs' frames: two buffers, one a lane.
pub(super) struct Frames {
    installation: Occupied<'static, Installation>,
    rooms: [FrameRoom; 2],
}

/// A lane of a run: its buffer, its counts and this repeat's end.
struct Running {
    lane: Lane,
    buffer: Index<2>,
    ends: LaneEnds,
    ended: Option<Ended>,
    /// MEASURE: its collision bit rose, and it was left.
    left: bool,
}

/// MEASURE: how a queue that was left after its collision ended.
fn left(running: &mut Running, ended: &Ended) {
    if !core::mem::take(&mut running.left) {
        return;
    }
    let ends = &mut running.ends;
    ends.collided = ends.collided.saturating_add(1);
    match ended {
        Ended::Completed { micros, .. } => {
            ends.left_shortest_micros = if ends.left_completed == 0 {
                *micros
            } else {
                ends.left_shortest_micros.min(*micros)
            };
            ends.left_longest_micros = ends.left_longest_micros.max(*micros);
            ends.left_completed = ends.left_completed.saturating_add(1);
        }
        Ended::TimedOut(..) => ends.left_edge = ends.left_edge.saturating_add(1),
        Ended::Silent(_) | Ended::Collided(_) => {
            ends.left_silent = ends.left_silent.saturating_add(1);
        }
    }
}

impl Frames {
    pub(super) fn claim(
        (buffers, table): (
            oer_portable_memory_placement::Right<super::OfQueues>,
            oer_portable_memory_placement::Right<super::OfQueuesTable>,
        ),
    ) -> Result<Self, Failure> {
        let into = INSTALLATION
            .try_init(MaybeUninit::uninit())
            .ok_or((PHASE, 2))?;
        let (arena, mut fresh) = Arena::<QueuesTx, PLACE>::claim(buffers);
        let (Some(first), Some(second)) = (fresh.next(), fresh.next()) else {
            return Err((PHASE, 7));
        };
        let installation = Installation::claim(into, arena, TABLE.take(table));
        Ok(Self {
            installation,
            rooms: [first, second].map(|handle| TxRoom::of(arena.whole(handle))),
        })
    }

    /// The frame of `running`'s lane laid and its queue started.
    fn publish(
        &mut self,
        blocks: &mut Blocks,
        access: &mut OpenMac,
        running: &Running,
        frame: &ProbeRequest,
        powers: &TxPowerTable,
    ) {
        let buffer = running.buffer;
        let room = buffer.slot(&mut self.rooms);
        for (offset, cell) in room.as_mut().iter_mut().enumerate() {
            *cell = frame.octet(offset);
        }
        let whole = Length::constant::<OCTETS>();
        let psdu = self.installation.lay(buffer, room, TxMic::None, whole);
        room.publish(TxPublication::default());
        self.installation.link(buffer, None);
        match bank(running.lane.queue) {
            Bank::Low(queue, _) => access.transmit().start_chain_tx(
                queue,
                &self.installation,
                buffer,
                program(&running.lane, psdu, powers),
            ),
            Bank::High(at) => {
                blocks.start_high(&running.lane, at, self.installation.head(buffer), powers)
            }
        }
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
            left: false,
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
                    if matches!(request.channel, service::ChannelStays::Held) {
                        blocks.channel(Channel::Held);
                    }
                    self.publish(&mut blocks, access, &lane, &frame(&lane), powers);
                }
                Some(against) => {
                    blocks.channel(Channel::Held);
                    let (one, other) = if lane_first {
                        (&lane, against)
                    } else {
                        (against, &lane)
                    };
                    self.publish(&mut blocks, access, one, &frame(one), powers);
                    self.publish(&mut blocks, access, other, &frame(other), powers);
                    if matches!(request.channel, service::ChannelStays::Free) {
                        blocks.channel(Channel::Released);
                    }
                }
            }
            let began = timer.now();
            let bound = began
                .checked_add(Duration::from_micros(
                    BOUND_MICROS.max(2_048 * u64::from(request.lifetime_tu) + BOUND_MICROS),
                ))
                .ok_or((PHASE, 4))?;
            for poll in 0_u32.. {
                let now = timer.now();
                let micros = now.saturating_duration_since(began).record_micros();
                let mut open = false;
                let mut interrupt = None;
                for running in core::iter::once(&mut lane).chain(&mut against) {
                    if running.ended.is_some() {
                        continue;
                    }
                    let queue = running.lane.queue;
                    let risen = match blocks.risen(queue) {
                        Risen::Collision if !matches!(request.loser, service::Loser::Stopped) => {
                            running.left = true;
                            if matches!(request.loser, service::Loser::Acknowledged) {
                                blocks.acknowledge(queue);
                            }
                            // Its other two ends, behind a bit that stands.
                            blocks.edge(queue)
                        }
                        risen => risen,
                    };
                    running.ended = match risen {
                        Risen::Completion => {
                            let interrupt = *interrupt.get_or_insert_with(|| blocks.interrupt());
                            let status = blocks.status(queue);
                            blocks.disable(queue);
                            blocks.acknowledge(queue);
                            Some(Ended::Completed {
                                poll,
                                micros,
                                interrupt,
                                status,
                            })
                        }
                        Risen::Collision => Some(Ended::Collided(blocks.stop(queue, timer))),
                        Risen::Timeout => Some(Ended::TimedOut(blocks.stop(queue, timer), micros)),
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
            left(&mut lane, &ended);
            count(&mut lane.ends, &ended);
            if let Some(against) = &mut against {
                let other = against.ended.take().ok_or((PHASE, 6))?;
                whole &= matches!(other, Ended::Completed { .. });
                left(against, &other);
                count(&mut against.ends, &other);
                let order = if lane_first {
                    &mut published_first
                } else {
                    &mut published_second
                };
                first(order, &ended, &other);
            }
            if !whole {
                let sent = sender
                    .probe_request(access, station, 0, 0, service::Rate::Ofdm6M, timer)
                    .await;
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
