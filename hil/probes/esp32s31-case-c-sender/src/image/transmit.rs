//! The sender's transmit half: frames of case C (`tasks/154`, `159`), of
//! cell E (`tasks/161`), the host's singles and bursts, and the keyed
//! check of `tasks/712` (Q4), each laid in the book (`Book`) and sent
//! through the port's device (`TxDevice`) on hardware queue zero, one
//! frame at a time, its end awaited and settled through the port.
//!
//! The probe is its own engine here: its program is the backend's
//! direct-MPDU profile at the frame's rate with the calibrated power of the
//! MAC's table; its contention is AIFSN 2 with no backoff drawn, as the
//! probe's frames always went; its lifetime is [`LIFETIME_TU`], past which
//! the hardware's timeout ends a frame the air did not take. After every
//! settlement each buffer's every byte is compared with what was laid
//! there: the MAC only reads a transmit buffer, and a byte it changed is
//! counted and the first named.
use super::{Duration, Failure, Timer, service, wait_micros};
use crate::radio::Sources;
use core::mem::MaybeUninit;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::space::ChipDma;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::{
    TX_ENTRY_BYTES, TX_TAIL_BYTES, TxBufferBytes, TxInstallation, TxPlace,
};
use oer_chips_esp32s31_hal::radio::ieee80211::init::query_tx_power_table;
use oer_chips_esp32s31_hal::radio::ieee80211::mac::WifiMacHal;
use oer_chips_esp32s31_hal::radio::ieee80211::registers::Chip;
use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::{TxQueues, TxStopReset};
use oer_chips_esp32s31_hal::system::owner::RadioAccess;
use oer_chips_esp32s31_hal::types::{
    MacCcmpKeyIdentity, MacCryptoInterface, MacKeyInstallOutcome, MacLegacyLength, MacLegacyRate,
    MacLegacyTxParameters, MacLegacyTxProgram, MacLegacyTxResponse, MacSppMode, MacTxControlFrame,
    MacTxPowerCode, MacTxPowerTable, MacTxProgram, MacTxProtection, MacTxQueueIndex,
    MacTxQueueSettings,
};
use oer_chips_esp32s31_radio_ieee80211_port::transmit::{
    NoAggregate, NoDenial, Programmed, QueueProgram, Solicits, TX_QUEUES, TxAir, TxAnomaly,
    TxDevice, TxFrame, TxIndication, TxLink, TxObservation,
};
use oer_chips_family_radio_ieee80211_transmit_book::{Book, Chain, Observation, Port};
use oer_portable_bounded::Index;
use oer_portable_bounded::Length;
use oer_portable_bounded::bits::U8;
use oer_portable_memory::Occupied;
use oer_portable_settle::SettleCounter;
use oer_protocols_ieee80211_contracts_port::owner::Station;
use oer_protocols_ieee80211_contracts_port::{
    Backoff, BackoffDraw, ByCategory, Contention, Delivery, EdcaParameterSet,
    Ieee80211Capabilities, IndeterminateCause, Joins, LowerMacCapabilities, PhyRate, Ppdu, Publish,
    Published, RemainingLifetime, Sent, Settlement, SingleEnd, SingleResponse, SupportedEdca,
    TxOutcome, TxPort, Withdrawn,
};
use oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet;
use oer_protocols_ieee80211_wire::frame::set_retry_bit;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
use oer_protocols_ieee80211_wire::tsf::TimeUnits;
use service::Rate;

/// Case C's longest frame (`tasks/154`, `159`): the provenance series' 1 500.
pub(super) const FRAME: usize = 1_500;
/// The buffers: one frame laid at a time, and one more whose bytes every
/// comparison reads too.
const BUFFERS: usize = 2;
/// The time a frame has to leave, in TU: past it the hardware's timeout
/// ends a frame the air did not take, and the burst goes on.
const LIFETIME_TU: u16 = 20;
/// How long a frame's settlement is awaited: its lifetime and as much
/// again for its end to be read.
pub(super) const BOUND_MS: u32 = 2 * LIFETIME_TU as u32 + 1;
/// The access category every frame goes in.
const CATEGORY: WmmAccessCategory = WmmAccessCategory::BestEffort;
/// The transmit queue every frame goes on: every category's.
const QUEUE: MacTxQueueIndex = MacTxQueueIndex::Zero;

/// The capabilities the probe's contention and lifetime are checked
/// against: the chip's queue count and backoff field; no HE.
pub(super) struct Caps;

impl Ieee80211Capabilities for Caps {
    type SppScope = oer_protocols_ieee80211_wire::security::spp::Association;
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        bands: oer_protocols_ieee80211_contracts_port::Band::Ghz2_4.set(),
        formats: oer_protocols_ieee80211_contracts_port::FormatWidths {
            non_ht: oer_protocols_ieee80211_contracts_port::Width::Mhz20.set(),
            ht: oer_protocols_ieee80211_contracts_port::Width::Mhz20.set(),
            he: oer_protocols_ieee80211_contracts_port::Width::Mhz20.set(),
        },
        rates: oer_protocols_ieee80211_contracts_port::RateSupport {
            dsss_cck: oer_protocols_ieee80211_contracts_port::Support::Supported,
            ofdm: oer_protocols_ieee80211_contracts_port::Support::Supported,
            ht_max_mcs: oer_protocols_ieee80211_wire::phy::HtMcs::new(7),
            he_max_mcs: oer_protocols_ieee80211_wire::phy::HeMcs::new(9),
            he_dcm: oer_protocols_ieee80211_contracts_port::Support::Unsupported,
            he_ldpc: oer_protocols_ieee80211_contracts_port::Support::Unsupported,
            spatial_streams: 1,
        },
        services: oer_protocols_ieee80211_contracts_port::HardwareService::Fcs.set(),
        tx_queues: 4,
        max_mpdu_length: 2304,
        tx_power_ceiling_min_dbm: Some(oer_protocols_ieee80211_wire::power::Dbm::new(0)),
        individual_no_ack: oer_protocols_ieee80211_contracts_port::PhyFormat::NonHt.set(),
        station_receive_filters: oer_protocols_ieee80211_contracts_port::ReceiveRule::BSS_MEMBER,
        access_point_receive_filters:
            oer_protocols_ieee80211_contracts_port::ReceiveRule::BSS_MEMBER,
        rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
        rx_block_ack_max_window: 64,
        rx_amsdu_in_ampdu: true,
        edca_max_aifsn: 15,
        edca_max_cw_exponent: 10,
        edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
            u16::MAX,
        ),
    };
}

/// The standard's contention with the probe's lifetime in every category.
const EDCA: SupportedEdca<Caps> = match SupportedEdca::new(EdcaParameterSet::from_time_units(
    WmmParameterSet::STANDARD_DEFAULT,
    ByCategory {
        best_effort: TimeUnits::new(LIFETIME_TU),
        background: TimeUnits::new(LIFETIME_TU),
        video: TimeUnits::new(LIFETIME_TU),
        voice: TimeUnits::new(LIFETIME_TU),
    },
)) {
    Some(edca) => edca,
    None => panic!("the probe's EDCA set fits its capabilities"),
};
/// Every frame's contention: AIFSN 2, no backoff drawn.
const CONTENTION: Contention<Caps> = Contention {
    aifsn: U8::constant::<2>(),
    backoff: Backoff::draw(EDCA.least(CATEGORY), BackoffDraw(0)),
};
/// Every frame's lifetime: a frame is laid and started at once.
const LIFETIME: RemainingLifetime = EDCA.remaining(CATEGORY, Duration::ZERO);

/// The phases the transmit half's failures name.
pub(super) mod tx_phase {
    pub const PLACE: u32 = 30;
    pub const FRAME: u32 = 32;
    pub const START: u32 = 33;
    pub const END: u32 = 34;
    pub const KEY: u32 = 36;
}

/// A frame's plan: its rate and the response it solicits.
#[derive(Clone, Copy)]
pub(super) struct Plan {
    rate: Rate,
    solicits: Solicits,
}

/// Whether the settlement keeps a frame once and sends it again.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Keep {
    /// It leaves at its first end.
    #[default]
    Never,
    /// It stays at its first end, marked Retry, and leaves at its second.
    Once,
}

/// A frame's record in the book.
#[derive(Clone, Copy, Default)]
struct Record {
    keep: Keep,
}

/// The probe's program: the backend's direct-MPDU profile
/// (`LegacyTxConfig::management`) at the plan's rate, the data power the
/// MAC's table holds for that rate.
pub(super) struct Program;

impl QueueProgram<Plan> for Program {
    fn single<const BYTES: usize>(
        &self,
        plan: &Plan,
        frame: TxFrame<BYTES>,
        settings: MacTxQueueSettings,
        powers: &MacTxPowerTable,
    ) -> Programmed {
        let rate = legacy(plan.rate);
        Programmed {
            program: MacTxProgram::Legacy(MacLegacyTxProgram::new(MacLegacyTxParameters {
                control: MacTxControlFrame {
                    protection: MacTxProtection::None,
                    rate: MacLegacyRate::Ofdm6M,
                    power_primary: MacTxPowerCode::new(0),
                    power_alternate: MacTxPowerCode::new(0),
                },
                rate,
                length: MacLegacyLength::of_psdu(frame.psdu),
                data_power: MacTxPowerCode::of_index(powers.at(rate.code()).primary),
                response: match plan.solicits {
                    Solicits::Nothing => MacLegacyTxResponse::None,
                    Solicits::Ack => MacLegacyTxResponse::Ack,
                    Solicits::BlockAck => MacLegacyTxResponse::BlockAck,
                },
                queue: settings,
            })),
            rate: PhyRate::Legacy(air(plan.rate)),
            solicits: plan.solicits,
        }
    }
}

/// The MAC's rate of the service's rate.
const fn legacy(rate: Rate) -> MacLegacyRate {
    match rate {
        Rate::Ofdm6M => MacLegacyRate::Ofdm6M,
        Rate::Ofdm9M => MacLegacyRate::Ofdm9M,
        Rate::Ofdm12M => MacLegacyRate::Ofdm12M,
        Rate::Ofdm18M => MacLegacyRate::Ofdm18M,
        Rate::Ofdm24M => MacLegacyRate::Ofdm24M,
        Rate::Ofdm36M => MacLegacyRate::Ofdm36M,
        Rate::Ofdm48M => MacLegacyRate::Ofdm48M,
        Rate::Ofdm54M => MacLegacyRate::Ofdm54M,
    }
}

/// The air's rate of the service's rate.
const fn air(rate: Rate) -> LegacyRate {
    match rate {
        Rate::Ofdm6M => LegacyRate::Ofdm6M,
        Rate::Ofdm9M => LegacyRate::Ofdm9M,
        Rate::Ofdm12M => LegacyRate::Ofdm12M,
        Rate::Ofdm18M => LegacyRate::Ofdm18M,
        Rate::Ofdm24M => LegacyRate::Ofdm24M,
        Rate::Ofdm36M => LegacyRate::Ofdm36M,
        Rate::Ofdm48M => LegacyRate::Ofdm48M,
        Rate::Ofdm54M => LegacyRate::Ofdm54M,
    }
}

/// The one told of an anomaly: the count of its raises.
#[derive(Default)]
struct Raised(u32);

impl TxIndication for Raised {
    fn raise(&mut self) {
        self.0 = self.0.saturating_add(1);
    }
}

/// One frame's publication: its plan, alone.
struct Publication(Plan);

impl Publish<Record, Plan, NoAggregate, Caps> for Publication {
    fn first(&mut self, _head: &Record, _next: Option<&Record>) -> Option<Ppdu<Plan, NoAggregate>> {
        Some(Ppdu::Single(self.0))
    }

    fn joins(&mut self, _next: &Record) -> Joins {
        Joins::No
    }

    fn contention(&mut self) -> Contention<Caps> {
        CONTENTION
    }

    fn lifetime<'r>(
        &mut self,
        _head: &'r Record,
        _rest: impl Iterator<Item = &'r Record>,
    ) -> RemainingLifetime
    where
        Record: 'r,
    {
        LIFETIME
    }
}

type Installation = TxInstallation<BUFFERS, FRAME>;
type ChainOf = Chain<Plan, NoAggregate>;
type Air = TxAir<ChainOf, BUFFERS, FRAME>;
type TxBook = Book<Record, BUFFERS, TX_QUEUES>;
type Device<'a, 'm, K> = TxDevice<'a, 'm, Chip, Program, K, Raised, ChainOf, BUFFERS, FRAME>;
type ProbePort<'p, 'a, 'm, K> = Port<'p, Record, Device<'a, 'm, K>, BUFFERS, TX_QUEUES>;
type Ack = <TxObservation as Observation>::Ack;

oer_chips_esp32s31_hal::dma_static! {
    static TX_PLACE: TxPlace<BUFFERS, FRAME> = zeroed in block "case_c_sender_tx";
}
static INSTALLATION_PLACE: static_cell::StaticCell<MaybeUninit<Installation>> =
    static_cell::StaticCell::new();
static AIR_PLACE: static_cell::StaticCell<MaybeUninit<Air>> = static_cell::StaticCell::new();
static BOOK_PLACE: static_cell::StaticCell<MaybeUninit<TxBook>> = static_cell::StaticCell::new();
static POWERS: static_cell::StaticCell<MacTxPowerTable> = static_cell::StaticCell::new();
static LAID: static_cell::StaticCell<Laid> = static_cell::StaticCell::new();

/// A buffer's bytes as the probe laid them.
struct Bytes {
    entry: [u8; TX_ENTRY_BYTES],
    mpdu: [u8; FRAME],
    tail: [u8; TX_TAIL_BYTES],
}

/// Every buffer's bytes as the probe laid them, compared after each
/// settlement.
struct Laid([Bytes; BUFFERS]);

/// What the comparisons found, in all.
#[derive(Clone, Copy, Default)]
struct Changes {
    /// The bytes found changed.
    bytes: u32,
    /// The first of them.
    first: Option<service::ChangedByte>,
    /// The Retry bits the probe's own rewrite set, which are no change.
    retries: u16,
}

impl Laid {
    /// Copy every buffer's bytes as they lie.
    fn take(&mut self, installation: &Installation) {
        for (at, copy) in Index::<BUFFERS>::every().into_iter().zip(&mut self.0) {
            let TxBufferBytes { entry, mpdu, tail } = installation.bytes(at);
            copy.entry = *entry;
            copy.mpdu = *mpdu;
            copy.tail = *tail;
        }
    }

    /// Compare every buffer's bytes with the copy, then copy them anew: a
    /// change is counted once. A frame `kept` was rewritten by the probe:
    /// its Retry bit (Frame Control's second octet, IEEE 802.11-2020
    /// 9.2.4.1.6) is no change.
    fn compare(&mut self, installation: &Installation, frame: u16, kept: Keep, into: &mut Changes) {
        for (at, copy) in Index::<BUFFERS>::every().into_iter().zip(&self.0) {
            let TxBufferBytes { entry, mpdu, tail } = installation.bytes(at);
            // The whole buffer compared at once first: a walk byte by byte
            // over both buffers after every completion costs the rounds
            // about 0.6 ms a frame (tasks/712's stand run of 3ef696af1).
            if entry == &copy.entry && mpdu == &copy.mpdu && tail == &copy.tail {
                continue;
            }
            let found = entry.iter().chain(mpdu).chain(tail);
            let laid = copy.entry.iter().chain(&copy.mpdu).chain(&copy.tail);
            for (offset, (&found, &laid)) in found.zip(laid).enumerate() {
                if found == laid {
                    continue;
                }
                if kept == Keep::Once && offset == TX_ENTRY_BYTES + 1 && found == laid | 0x08 {
                    into.retries = into.retries.saturating_add(1);
                    continue;
                }
                into.bytes = into.bytes.saturating_add(1);
                if into.first.is_none() {
                    into.first = Some(service::ChangedByte {
                        frame,
                        buffer: u8::try_from(at.get()).unwrap_or(u8::MAX),
                        offset: u16::try_from(offset).unwrap_or(u16::MAX),
                        laid,
                        found,
                    });
                }
            }
        }
        self.take(installation);
    }
}

/// How a frame's cipher is laid.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Cipher {
    /// Open, or sealed before it was laid: no MIC appended.
    Open,
    /// Sealed by the MAC with key entry zero's key: its MIC appended.
    Ccmp128,
}

/// One frame as the probe sends it.
#[derive(Clone, Copy)]
struct Frame {
    /// Its number in its series, for the comparisons.
    number: u16,
    /// Its MPDU's octets, before any MIC the MAC appends.
    length: usize,
    /// How its cipher is laid.
    cipher: Cipher,
    /// Its plan.
    plan: Plan,
    /// Whether it is kept once.
    keep: Keep,
}

/// What one frame's attempts ended in: the first's end and, for a frame
/// kept once, the second's.
#[derive(Clone, Copy)]
struct Ended {
    first: service::FrameEnd,
    again: Option<service::FrameEnd>,
}

/// The transmit half, held for the run: the installation, the device's
/// place, the book, the power table and the copy of what was laid.
pub(super) struct Sender {
    installation: Occupied<'static, Installation>,
    air: Occupied<'static, Air>,
    book: &'static mut TxBook,
    powers: &'static MacTxPowerTable,
    laid: &'static mut Laid,
    raised: Raised,
    /// What the comparisons found since the last [`Sender::changes`].
    changes: Changes,
}

/// The transmit half over the opening's queue rights: the place claimed,
/// the power table the PHY's profile gives (the one the MAC's cold start
/// wrote), every buffer's bytes copied.
pub(super) fn prepare(sources: &mut Sources, queues: TxQueues) -> Result<Sender, Failure> {
    let place = TX_PLACE.take().ok_or((tx_phase::PLACE, 1))?;
    let into = INSTALLATION_PLACE
        .try_init(MaybeUninit::uninit())
        .ok_or((tx_phase::PLACE, 2))?;
    let installation =
        Installation::claim::<ChipDma>(into, place).map_err(|_| (tx_phase::PLACE, 3))?;
    let into = AIR_PLACE
        .try_init(MaybeUninit::uninit())
        .ok_or((tx_phase::PLACE, 4))?;
    let air = Air::build(into, queues);
    let into = BOOK_PLACE
        .try_init(MaybeUninit::uninit())
        .ok_or((tx_phase::PLACE, 5))?;
    let queue = Index::FIRST;
    let book = Book::place(
        into,
        ByCategory {
            best_effort: queue,
            background: queue,
            video: queue,
            voice: queue,
        },
    );
    let powers = POWERS
        .try_init(query_tx_power_table(sources))
        .ok_or((tx_phase::PLACE, 6))?;
    let laid = LAID
        .try_init(Laid(core::array::from_fn(|_| Bytes {
            entry: [0; TX_ENTRY_BYTES],
            mpdu: [0; FRAME],
            tail: [0; TX_TAIL_BYTES],
        })))
        .ok_or((tx_phase::PLACE, 7))?;
    laid.take(&installation);
    Ok(Sender {
        installation,
        air,
        book,
        powers,
        laid,
        raised: Raised::default(),
        changes: Changes::default(),
    })
}

impl Sender {
    /// `f` with the port: the book and the device, lent for the call.
    fn with_port<K: SettleCounter, T>(
        &mut self,
        access: &mut RadioAccess,
        counter: &K,
        f: impl FnOnce(&mut ProbePort<'_, '_, '_, K>) -> T,
    ) -> T {
        let mut mac: WifiMacHal<'_, Chip> = access.wifi_mac_hal();
        let mut device = TxDevice {
            mac: &mut mac,
            installation: &mut self.installation,
            air: &mut self.air,
            program: &Program,
            powers: self.powers,
            counter,
            indication: &mut self.raised,
        };
        f(&mut Port {
            book: &mut *self.book,
            device: &mut device,
        })
    }

    /// The frame `frame` describes, each octet `byte(offset)`, laid and
    /// sent, each attempt awaited and settled; a frame kept once goes
    /// twice.
    async fn send(
        &mut self,
        access: &mut RadioAccess,
        timer: &(impl Timer + SettleCounter),
        frame: Frame,
        byte: impl Fn(usize) -> u8,
    ) -> Result<Ended, Failure> {
        let Frame {
            number: frame,
            length,
            cipher,
            plan,
            keep,
        } = frame;
        let length = Length::<FRAME>::new(length).map_err(|_| (tx_phase::FRAME, 0))?;
        let laid = self.with_port(access, timer, |port| {
            let write = |mpdu: &mut [u8]| {
                for (offset, cell) in mpdu.iter_mut().take(length.get()).enumerate() {
                    *cell = byte(offset);
                }
                length
            };
            let record = Record { keep };
            match cipher {
                Cipher::Open => port.lay(CATEGORY, &TxLink::<Station>::OPEN, record, write),
                Cipher::Ccmp128 => port.lay(CATEGORY, &TxLink::<Station>::CCMP128, record, write),
            }
        });
        laid.map_err(|_| (tx_phase::FRAME, 1))?;
        self.laid.take(&self.installation);
        let first = self.attempt(access, timer, frame, plan).await?;
        let again = match first.kept {
            Keep::Never => None,
            Keep::Once => Some(self.attempt(access, timer, frame, plan).await?.end),
        };
        Ok(Ended {
            first: first.end,
            again,
        })
    }

    /// The frame at the queue's front published, its end awaited for at
    /// most [`BOUND_MS`] and settled, every buffer compared.
    async fn attempt(
        &mut self,
        access: &mut RadioAccess,
        timer: &(impl Timer + SettleCounter),
        frame: u16,
        plan: Plan,
    ) -> Result<Attempt, Failure> {
        match self.with_port(access, timer, |port| {
            port.publish::<Caps>(CATEGORY, &mut Publication(plan))
        }) {
            Published::Sent => {}
            Published::Nothing => return Err((tx_phase::START, 1)),
            Published::Busy => return Err((tx_phase::START, 2)),
        }
        let end = timer
            .now()
            .checked_add(Duration::from_millis(BOUND_MS.into()))
            .ok_or((tx_phase::END, 0))?;
        loop {
            let settled = self.with_port(access, timer, |port| {
                port.settle(|_, sent| Settling::new(sent.into()))
            });
            if let Some(settled) = settled {
                let kept = settled.kept;
                self.laid
                    .compare(&self.installation, frame, kept, &mut self.changes);
                return Ok(Attempt {
                    end: settled.end,
                    kept,
                });
            }
            if timer.now() >= end {
                // The frame may still be the hardware's: the device's
                // diagnostic, if it holds an anomaly, names it.
                return Err((
                    tx_phase::END,
                    match self.air.anomaly().map(|record| record.observed) {
                        None => 1,
                        Some(TxAnomaly::Completion(_)) => 2,
                        Some(TxAnomaly::DetachStuck) => 3,
                    },
                ));
            }
            wait_micros(timer, 50).await;
        }
    }

    /// What the comparisons found since the last call, taken.
    fn changes(&mut self) -> Changes {
        core::mem::take(&mut self.changes)
    }

    /// The transmit half's take-down at the MAC's reset: every chain the
    /// reset ended settled, what rests withdrawn, the queues' rights back.
    pub(super) fn retire(
        mut self,
        access: &mut RadioAccess,
        counter: &impl SettleCounter,
        reset: TxStopReset,
    ) {
        self.air.ended_by_reset(&reset);
        self.with_port(access, counter, |port| {
            for _ in 0..BUFFERS {
                if port.settle(|_, sent| Settling::new(sent.into())).is_none() {
                    break;
                }
            }
            for _ in 0..BUFFERS {
                if !matches!(port.withdraw(CATEGORY, |_| true), Withdrawn::Taken(_)) {
                    break;
                }
            }
        });
        let Self { air, .. } = self;
        TxAir::retire(air, reset);
    }
}

/// An attempt's end and whether its frame stays for another.
struct Attempt {
    end: service::FrameEnd,
    kept: Keep,
}

/// A single's outcome on this device.
type Outcome = TxOutcome<SingleEnd<Ack, NoDenial>>;

/// What a settlement learns of an ended chain: a single's outcome.
struct Single(Outcome);

impl From<Sent<Plan, NoAggregate, Ack, <TxObservation as Observation>::BlockAck, NoDenial>>
    for Single
{
    fn from(
        sent: Sent<Plan, NoAggregate, Ack, <TxObservation as Observation>::BlockAck, NoDenial>,
    ) -> Self {
        match sent {
            Sent::Single { outcome, .. } => Self(outcome),
            Sent::Aggregate { plan, .. } => match plan {},
        }
    }
}

/// The probe's settlement of one frame's chain: a frame to keep once is
/// kept, marked Retry; every other leaves.
struct Settling {
    end: service::FrameEnd,
    kept: Keep,
}

impl Settling {
    fn new(sent: Single) -> Self {
        Self {
            end: end(sent.0),
            kept: Keep::Never,
        }
    }
}

impl Settlement<Record> for Settling {
    fn frame(&mut self, record: &mut Record) -> Delivery {
        match record.keep {
            Keep::Never => Delivery::Leaves,
            Keep::Once => {
                record.keep = Keep::Never;
                self.kept = Keep::Once;
                Delivery::Kept
            }
        }
    }

    fn retry(&mut self, _record: &Record, mpdu: &mut [u8]) {
        if let Some(control) = mpdu.first_chunk_mut::<2>() {
            set_retry_bit(control);
        }
    }

    fn done(&mut self, _record: Record) {}
}

/// A single's outcome in the service's words.
fn end(outcome: Outcome) -> service::FrameEnd {
    match outcome {
        TxOutcome::Ended(SingleEnd::Delivered { response, .. }) => match response {
            SingleResponse::Unsolicited => service::FrameEnd::Sent,
            SingleResponse::Ack(_) | SingleResponse::BlockAck { .. } => {
                service::FrameEnd::Acknowledged
            }
        },
        TxOutcome::Ended(SingleEnd::AckTimeout(_)) => service::FrameEnd::AckTimeout,
        TxOutcome::Ended(SingleEnd::CtsTimeout(_)) => service::FrameEnd::CtsTimeout,
        TxOutcome::Ended(SingleEnd::ContentionLimit(_)) => service::FrameEnd::ContentionLimit,
        TxOutcome::Ended(SingleEnd::AirDenied { denial, .. }) => match denial {},
        TxOutcome::Expired { .. } => service::FrameEnd::Expired,
        TxOutcome::Withdrawn(_) => service::FrameEnd::Withdrawn,
        TxOutcome::Indeterminate(IndeterminateCause::HardwareTimeout) => {
            service::FrameEnd::HardwareTimeout
        }
        TxOutcome::Indeterminate(IndeterminateCause::KeyRefused) => service::FrameEnd::KeyRefused,
        TxOutcome::Indeterminate(IndeterminateCause::Aborted) => service::FrameEnd::Aborted,
    }
}

/// A frame's three addresses (IEEE 802.11-2020 9.3.2.1): Address 1 the
/// receiver (the peer, or a group address), Address 2 the transmitter,
/// Address 3 the BSSID (the peer).
#[derive(Clone, Copy)]
pub(super) struct Addresses {
    pub(super) receiver: [u8; 6],
    pub(super) transmitter: [u8; 6],
    pub(super) bssid: [u8; 6],
}

/// One non-QoS Data frame: its addresses, its `length` octets (without its
/// FCS), the sender's frame number `sequence` and its rate.
#[derive(Clone, Copy)]
pub(super) struct Data {
    pub(super) addresses: Addresses,
    pub(super) length: usize,
    pub(super) sequence: u16,
    pub(super) rate: Rate,
}

/// The CCMP header's octets (IEEE 802.11-2020 12.5.3.2).
const CCMP_HEADER: usize = 8;
/// The Protected Frame bit of Frame Control's second octet (9.2.4.1.9).
const PROTECTED: u8 = 0x40;

/// The non-QoS Data header of `data` (IEEE 802.11-2020 9.3.2.1): Frame
/// Control (type Data, subtype Data, Protected when `cipher` is CCMP),
/// Duration, the three addresses, Sequence Control (9.2.4.4: the sender's
/// frame number, fragment 0).
fn data_header(data: &Data, cipher: Cipher) -> [u8; 24] {
    let mut header = [0_u8; 24];
    header[0] = 0x08;
    if cipher == Cipher::Ccmp128 {
        header[1] = PROTECTED;
    }
    let [low, high] = data.sequence.wrapping_shl(4).to_le_bytes();
    header[22] = low;
    header[23] = high;
    for (cell, byte) in header[4..10].iter_mut().zip(data.addresses.receiver) {
        *cell = byte;
    }
    for (cell, byte) in header[10..16].iter_mut().zip(data.addresses.transmitter) {
        *cell = byte;
    }
    for (cell, byte) in header[16..22].iter_mut().zip(data.addresses.bssid) {
        *cell = byte;
    }
    header
}

/// The CCMP header of packet number `pn`, key 0, ExtIV (IEEE 802.11-2020
/// 12.5.3.2, Figure 12-16).
fn ccmp_header(pn: u64) -> [u8; CCMP_HEADER] {
    let [p0, p1, p2, p3, p4, p5, _, _] = pn.to_le_bytes();
    [p0, p1, 0, 0x20, p2, p3, p4, p5]
}

impl Sender {
    /// The frame `data` sent, awaited, its body each octet its offset's
    /// low byte: its end.
    pub(super) async fn single(
        &mut self,
        access: &mut RadioAccess,
        data: Data,
        timer: &(impl Timer + SettleCounter),
    ) -> Result<service::FrameEnd, Failure> {
        let header = data_header(&data, Cipher::Open);
        let ended = self
            .send(
                access,
                timer,
                Frame {
                    number: 0,
                    length: data.length,
                    cipher: Cipher::Open,
                    plan: Plan {
                        rate: data.rate,
                        solicits: Solicits::Ack,
                    },
                    keep: Keep::Never,
                },
                |offset| header.get(offset).copied().unwrap_or(offset as u8),
            )
            .await?;
        Ok(ended.first)
    }

    /// A frame of `length` octets, each `byte(offset)`, built whole by the
    /// caller (case C's, or cell E's sealed in software), sent at 6 Mb/s,
    /// acknowledged by its receiver, awaited: its end.
    pub(super) async fn frame(
        &mut self,
        access: &mut RadioAccess,
        timer: &(impl Timer + SettleCounter),
        length: usize,
        byte: impl Fn(usize) -> u8,
    ) -> Result<service::FrameEnd, Failure> {
        let ended = self
            .send(
                access,
                timer,
                Frame {
                    number: 0,
                    length: length,
                    cipher: Cipher::Open,
                    plan: Plan {
                        rate: Rate::Ofdm6M,
                        solicits: Solicits::Ack,
                    },
                    keep: Keep::Never,
                },
                byte,
            )
            .await?;
        Ok(ended.first)
    }

    /// The keyed check (`tasks/712`, Q4 and K): the peer's pairwise key in
    /// key entry zero, then `frames` open frames of `data`'s shape and
    /// `frames` protected ones, each sealed by the MAC, alternately, the
    /// open first; every second protected frame kept once and sent again
    /// with Retry. The open frames select key entry zero too: they must
    /// leave in clear. The key is cleared at the end, also after a
    /// failure.
    pub(super) async fn keyed(
        &mut self,
        access: &mut RadioAccess,
        timer: &(impl Timer + SettleCounter),
        data: Data,
        frames: u16,
        sequence: &mut u16,
    ) -> Result<service::KeyedSent, Failure> {
        let mut hal = access.wifi_mac_hal();
        hal.configure_ccmp_association(MacCryptoInterface::Station, MacSppMode::Unauthenticated);
        let installed = hal.install_station_ccmp_entry(
            0,
            MacCcmpKeyIdentity::Pairwise {
                peer: data.addresses.receiver,
            },
            &crate::case_c::TEMPORAL_KEY,
            MacSppMode::Unauthenticated,
        );
        if installed != MacKeyInstallOutcome::Installed {
            return Err((tx_phase::KEY, 1));
        }
        let sent = self
            .keyed_frames(access, timer, data, frames, sequence)
            .await;
        access.wifi_mac_hal().clear_ccmp_entry(0);
        sent
    }

    /// The keyed check's frames, the key installed.
    async fn keyed_frames(
        &mut self,
        access: &mut RadioAccess,
        timer: &(impl Timer + SettleCounter),
        mut data: Data,
        frames: u16,
        sequence: &mut u16,
    ) -> Result<service::KeyedSent, Failure> {
        let _before = self.changes();
        let mut open = service::KindEnds::default();
        let mut keyed = service::KindEnds::default();
        let plan = Plan {
            rate: data.rate,
            solicits: Solicits::Ack,
        };
        let mut pn = 0_u64;
        for frame in 0..frames {
            data.sequence = super::next(sequence);
            let header = data_header(&data, Cipher::Open);
            let ended = self
                .send(
                    access,
                    timer,
                    Frame {
                        number: frame.saturating_mul(2),
                        length: data.length,
                        cipher: Cipher::Open,
                        plan: plan,
                        keep: Keep::Never,
                    },
                    |offset| header.get(offset).copied().unwrap_or(offset as u8),
                )
                .await?;
            count(&mut open, ended);
            data.sequence = super::next(sequence);
            pn = pn.saturating_add(1);
            let header = data_header(&data, Cipher::Ccmp128);
            let ccmp = ccmp_header(pn);
            let keep = if frame % 2 == 0 {
                Keep::Once
            } else {
                Keep::Never
            };
            let ended = self
                .send(
                    access,
                    timer,
                    Frame {
                        number: frame.saturating_mul(2).saturating_add(1),
                        length: data.length.saturating_add(CCMP_HEADER),
                        cipher: Cipher::Ccmp128,
                        plan: plan,
                        keep: keep,
                    },
                    |offset| match offset.checked_sub(header.len()) {
                        None => header.get(offset).copied().unwrap_or(0),
                        Some(at) => ccmp
                            .get(at)
                            .copied()
                            .unwrap_or(offset.wrapping_sub(CCMP_HEADER) as u8),
                    },
                )
                .await?;
            count(&mut keyed, ended);
        }
        let changes = self.changes();
        Ok(service::KeyedSent::Sent {
            open,
            keyed,
            changed: changes.bytes,
            first_changed: changes.first,
            retries: changes.retries,
            raised: self.raised.0,
        })
    }
}

/// `ended`'s attempts counted into `ends`.
fn count(ends: &mut service::KindEnds, ended: Ended) {
    ends.frames = ends.frames.saturating_add(1);
    for end in core::iter::once(ended.first).chain(ended.again) {
        let cell = match end {
            service::FrameEnd::Acknowledged => &mut ends.acknowledged,
            service::FrameEnd::AckTimeout => &mut ends.ack_timeouts,
            _ => &mut ends.other,
        };
        *cell = cell.saturating_add(1);
    }
    if ended.again.is_some() {
        ends.again = ends.again.saturating_add(1);
    }
}

/// The octets of a [`Sender::probe_request`]: its header and its two
/// elements.
const PROBE_LENGTH: usize = 24 + 2 + service::PROBE_SSID.len() + 3;
/// Where the Supported Rates element begins.
const PROBE_RATES: usize = 26 + service::PROBE_SSID.len();
/// The SSID element's length octet.
const PROBE_SSID_LENGTH: u8 = {
    let length = service::PROBE_SSID.len();
    if length > 32 {
        panic!("an SSID holds at most 32 octets");
    }
    length as u8
};

/// The byte at `offset` of a Probe Request's filling, `extra` octets past
/// its shortest: Vendor Specific elements (IEEE 802.11-2020 9.4.2.25,
/// element ID 221) of at most 255 octets each, none of one octet, their
/// bodies each byte its offset's low byte, but the first element's first
/// two: the sender's frame number `sequence`.
fn filling(offset: usize, extra: usize, sequence: u16) -> u8 {
    let [low, high] = sequence.to_le_bytes();
    match (offset, extra >= 4) {
        (2, true) => return low,
        (3, true) => return high,
        _ => {}
    }
    let (mut at, mut left) = (0_usize, extra);
    while left > 0 {
        let mut size = left.min(257);
        if left.saturating_sub(size) == 1 {
            size = size.saturating_sub(1);
        }
        if offset < at.saturating_add(size) {
            return match offset.saturating_sub(at) {
                0 => 221,
                1 => u8::try_from(size.saturating_sub(2)).unwrap_or(u8::MAX),
                _ => oer_portable_bounded::bits::U8::<8>::field_usize::<0>(offset).get(),
            };
        }
        at = at.saturating_add(size);
        left = left.saturating_sub(size);
    }
    0
}

impl Sender {
    /// One broadcast Probe Request from `station` of `length` octets (its
    /// shortest, [`PROBE_LENGTH`], up to [`FRAME`]), the sender's frame
    /// number `sequence` in its Sequence Control and its filling, awaited:
    /// its end. It solicits no response.
    ///
    /// IEEE 802.11-2020 9.3.3.9: Frame Control (type Management, subtype
    /// Probe Request), Duration, Address 1 and Address 3 the broadcast
    /// address, Address 2 the transmitter, Sequence Control; then the SSID
    /// element (9.4.2.2, element ID 0) of [`service::PROBE_SSID`], never
    /// the wildcard, and the Supported Rates element (9.4.2.3, element ID
    /// 1) with 6 Mb/s.
    pub(super) async fn probe_request(
        &mut self,
        access: &mut RadioAccess,
        station: [u8; 6],
        length: usize,
        sequence: u16,
        timer: &(impl Timer + SettleCounter),
    ) -> Result<service::FrameEnd, Failure> {
        #[expect(
            clippy::manual_clamp,
            reason = "`Ord::clamp` asserts its bounds at run time; this form has no panic path"
        )]
        let length = length.max(PROBE_LENGTH).min(FRAME);
        let extra = length.saturating_sub(PROBE_LENGTH);
        let mut frame = [0_u8; PROBE_LENGTH];
        frame[0] = 0x40;
        let [low, high] = sequence.wrapping_shl(4).to_le_bytes();
        frame[22] = low;
        frame[23] = high;
        for (cell, byte) in frame[4..10].iter_mut().zip([0xff; 6]) {
            *cell = byte;
        }
        for (cell, byte) in frame[10..16].iter_mut().zip(station) {
            *cell = byte;
        }
        for (cell, byte) in frame[16..22].iter_mut().zip([0xff; 6]) {
            *cell = byte;
        }
        let ssid = service::PROBE_SSID;
        frame[24] = 0;
        frame[25] = PROBE_SSID_LENGTH;
        for (cell, byte) in frame[26..].iter_mut().zip(ssid) {
            *cell = *byte;
        }
        frame[PROBE_RATES] = 1;
        frame[PROBE_RATES + 1] = 1;
        frame[PROBE_RATES + 2] = 0x0c;
        let ended = self
            .send(
                access,
                timer,
                Frame {
                    number: 0,
                    length: length,
                    cipher: Cipher::Open,
                    plan: Plan {
                        rate: Rate::Ofdm6M,
                        solicits: Solicits::Nothing,
                    },
                    keep: Keep::Never,
                },
                |offset| {
                    frame.get(offset).copied().unwrap_or_else(|| {
                        filling(offset.saturating_sub(PROBE_LENGTH), extra, sequence)
                    })
                },
            )
            .await?;
        Ok(ended.first)
    }
}

/// The ordinary queue as the MAC holds it now, in the service's words.
pub(super) fn queue_state(access: &mut RadioAccess) -> service::QueueState {
    use oer_chips_esp32s31_hal::types::MacTxQueueOwnership;
    let snapshot = access.wifi_mac_hal().ordinary_tx_queue_snapshot(QUEUE);
    service::QueueState {
        ownership: match snapshot.ownership {
            MacTxQueueOwnership::Idle => service::QueueOwnership::Idle,
            MacTxQueueOwnership::Enabled => service::QueueOwnership::Enabled,
            MacTxQueueOwnership::Valid => service::QueueOwnership::Valid,
            MacTxQueueOwnership::Published => service::QueueOwnership::Published,
        },
        raised: service::QueueRaised {
            completion: if snapshot.pending.completion() {
                service::QueueEvent::Raised
            } else {
                service::QueueEvent::Clear
            },
            timeout: if snapshot.pending.timeout() {
                service::QueueEvent::Raised
            } else {
                service::QueueEvent::Clear
            },
            collision: if snapshot.pending.collision() {
                service::QueueEvent::Raised
            } else {
                service::QueueEvent::Clear
            },
        },
        active_state: snapshot.mac_active_state,
        hang: service::HangCounters {
            rx: snapshot.hang.rx,
            tx: snapshot.hang.tx,
            rx_tx_hang: snapshot.hang.rx_tx_hang,
            rx_tx_panic: snapshot.hang.rx_tx_panic,
        },
    }
}

/// The ordinary queue's power codes as the MAC holds them now (`WIFI_MAC`
/// queue `POWER`, read through the HAL's queue snapshot), as snapshot
/// readings: the data primary and alternate, then the RTS primary and
/// alternate.
pub(super) fn queue_power(access: &mut RadioAccess) -> [service::Reading; 4] {
    let codes = access
        .wifi_mac_hal()
        .ordinary_tx_queue_snapshot(QUEUE)
        .power_codes;
    let mut index = 0_u8;
    codes.map(|code| {
        let reading = service::Reading {
            item: service::Item::MacTxQueuePower,
            index,
            value: service::Value::Signed(i32::from(code)),
        };
        index = index.saturating_add(1);
        reading
    })
}
