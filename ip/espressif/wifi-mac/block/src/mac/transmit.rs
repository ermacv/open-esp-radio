//! The ordinary EDCA TX queue transactions of the Wi-Fi MAC.
//!
//! Each transaction is the vendor's sequence over the generated parts' field
//! accessors; the descriptor head reaches `CONTROL%s` only through the typed
//! pointer setter, from a [`DmaRef`] the prepared DMA authority holds.

use core::marker::PhantomData;

use oer_portable_machine_mmio::{Fence, Placement, Reaches};
use oer_portable_memory_dma::{DmaRef, DmaWindow};
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_bounded::{Index, Set};

use super::values::{MacHeBssColor, MacTxPtiCount, MacTxQueueIndex, interface_bssid_select};
use super::{HangStatistics, Mac, Pti, TxPowerEntry, TxPowerIndex};
use crate::registers::{
    control,
    control_n::{self, PlcpFormat},
    data_length,
    dictionaries::{
        FecCoding, GuardInterval, HtChannelWidth, Interface, RtsErrorDetail, TxCompletionStatus,
        TxErrorDetail,
    },
    he_control,
    he_su_signal_a1::{self, GiLtf},
    he_su_signal_a2_length, ht_descriptor_counts, ht_signal,
    layouts::WifiTxDmaDescriptor,
    length_control::{self, RtsRate, TxopListSelect},
    plcp1::{self, Rate as PlcpRate, VectorFormat},
    power, primary, protection,
    pti::Txop,
    tx_block_ack_control_sequence_q0,
};

mod block_ack;
mod quantities;
mod queue;

pub use quantities::{
    MacAifsn, MacBackoff, MacHeApepLength, MacHeDcm, MacHeSpatialReuse, MacHtLength,
    MacLegacyLength, MacMinimumMpduLength, MacTxDescriptorCount, MacTxKey, MacTxTimeout,
    TX_CCMP_MIC_BYTES, TX_FCS_BYTES, TX_TAIL_BYTES, TxMic, TxPsdu,
};

/// The four power codes of an ordinary queue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacTxPowerCodes {
    pub data_primary: TxPowerIndex,
    pub data_alternate: TxPowerIndex,
    pub rts_primary: TxPowerIndex,
    pub rts_alternate: TxPowerIndex,
}

/// Read-only state of one ordinary hardware TX queue: a sequence of reads, not
/// one capture.
///
/// Who holds the queue and what it raised stand together, so that a real
/// publication is told from a stale completion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacOrdinaryTxQueueSnapshot {
    pub power_codes: MacTxPowerCodes,
    /// Shared MAC activity encoding sampled after the queue configuration.
    /// Vendor channel-stop code identifies TX/RX activity within this field;
    /// it does not define a transmit-start timestamp or a CCA/NAV state.
    pub mac_active_state: U32<{ control::ACTIVE_STATE_WIDTH }>,
    /// Cumulative hang counters sampled independently of queue/activity state.
    pub hang: HangStatistics,
    pub ownership: MacTxQueueOwnership,
    pub pending: MacTxQueuePending,
}

/// The queue's `ENABLE` and `VALID` bits as observed: who holds the queue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacTxQueueOwnership {
    /// Neither bit: software holds the queue.
    Idle,
    /// `ENABLE` alone.
    Enabled,
    /// `VALID` alone.
    Valid,
    /// Both bits: the queue is published to the hardware.
    Published,
}

oer_portable_values_bounded::members! {
    /// A result event of a queue.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum ResultEvent {
        Completion,
        Timeout,
        Collision,
    }
}

/// The queue's raised result events, each one independent of the others.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MacTxQueuePending(Set<ResultEvent>);

impl MacTxQueuePending {
    /// Whether the completion event is raised.
    pub fn completion(self) -> bool {
        self.0.contains(ResultEvent::Completion)
    }

    /// Whether the timeout event is raised.
    pub fn timeout(self) -> bool {
        self.0.contains(ResultEvent::Timeout)
    }

    /// Whether the collision event is raised.
    pub fn collision(self) -> bool {
        self.0.contains(ResultEvent::Collision)
    }
}

/// Closed argument projection of complete `hal_set_tx_pti`.
///
/// The four PTI fields are intentionally distinct: the vendor leaf accepts
/// independent values and writes them through five separate fresh-read RMW
/// edges after the scheduler priority edge.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacTxPtiProgram {
    pub scheduler_priority: Pti,
    pub pti_2: Pti,
    pub pti_1: Pti,
    pub pti_0: Pti,
    pub pti_3: Pti,
    pub count: MacTxPtiCount,
}

/// The preamble of a DSSS or CCK PPDU, as `oer_protocols_ieee80211_wire`'s
/// `DsssPreamble` names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacDsssPreamble {
    Long,
    Short,
}

/// One non-HT transmit rate, with the variants of
/// `oer_protocols_ieee80211_wire`'s `LegacyRate`.
///
/// It feeds two fields: `PLCP1%s.RATE` (`plcp1::Rate`, which also holds the
/// HT and HE rates) and `LENGTH_CONTROL%s.RTS_RATE` (`length_control::RtsRate`,
/// the non-HT rates alone), with the same code in each.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MacLegacyRate {
    #[default]
    Dsss1M,
    Dsss2M(MacDsssPreamble),
    Cck5M5(MacDsssPreamble),
    Cck11M(MacDsssPreamble),
    Ofdm6M,
    Ofdm9M,
    Ofdm12M,
    Ofdm18M,
    Ofdm24M,
    Ofdm36M,
    Ofdm48M,
    Ofdm54M,
}

impl MacLegacyRate {
    /// The rate's `PLCP1%s.RATE` value.
    pub const fn plcp_rate(self) -> PlcpRate {
        use MacDsssPreamble::{Long, Short};
        match self {
            Self::Dsss1M => PlcpRate::Dsss1mLong,
            Self::Dsss2M(Long) => PlcpRate::Dsss2mLong,
            Self::Dsss2M(Short) => PlcpRate::Dsss2mShort,
            Self::Cck5M5(Long) => PlcpRate::Cck5m5Long,
            Self::Cck5M5(Short) => PlcpRate::Cck5m5Short,
            Self::Cck11M(Long) => PlcpRate::Cck11mLong,
            Self::Cck11M(Short) => PlcpRate::Cck11mShort,
            Self::Ofdm6M => PlcpRate::Ofdm6m,
            Self::Ofdm9M => PlcpRate::Ofdm9m,
            Self::Ofdm12M => PlcpRate::Ofdm12m,
            Self::Ofdm18M => PlcpRate::Ofdm18m,
            Self::Ofdm24M => PlcpRate::Ofdm24m,
            Self::Ofdm36M => PlcpRate::Ofdm36m,
            Self::Ofdm48M => PlcpRate::Ofdm48m,
            Self::Ofdm54M => PlcpRate::Ofdm54m,
        }
    }

    /// The rate's `LENGTH_CONTROL%s.RTS_RATE` value.
    pub const fn rts_rate(self) -> RtsRate {
        use MacDsssPreamble::{Long, Short};
        match self {
            Self::Dsss1M => RtsRate::Dsss1mLong,
            Self::Dsss2M(Long) => RtsRate::Dsss2mLong,
            Self::Dsss2M(Short) => RtsRate::Dsss2mShort,
            Self::Cck5M5(Long) => RtsRate::Cck5m5Long,
            Self::Cck5M5(Short) => RtsRate::Cck5m5Short,
            Self::Cck11M(Long) => RtsRate::Cck11mLong,
            Self::Cck11M(Short) => RtsRate::Cck11mShort,
            Self::Ofdm6M => RtsRate::Ofdm6m,
            Self::Ofdm9M => RtsRate::Ofdm9m,
            Self::Ofdm12M => RtsRate::Ofdm12m,
            Self::Ofdm18M => RtsRate::Ofdm18m,
            Self::Ofdm24M => RtsRate::Ofdm24m,
            Self::Ofdm36M => RtsRate::Ofdm36m,
            Self::Ofdm48M => RtsRate::Ofdm48m,
            Self::Ofdm54M => RtsRate::Ofdm54m,
        }
    }

    /// The non-HT rate of a `PLCP1%s.RATE` value; an HT or HE rate has none.
    pub const fn from_plcp_rate(rate: PlcpRate) -> Option<Self> {
        use MacDsssPreamble::{Long, Short};
        match rate {
            PlcpRate::Dsss1mLong => Some(Self::Dsss1M),
            PlcpRate::Dsss2mLong => Some(Self::Dsss2M(Long)),
            PlcpRate::Dsss2mShort => Some(Self::Dsss2M(Short)),
            PlcpRate::Cck5m5Long => Some(Self::Cck5M5(Long)),
            PlcpRate::Cck5m5Short => Some(Self::Cck5M5(Short)),
            PlcpRate::Cck11mLong => Some(Self::Cck11M(Long)),
            PlcpRate::Cck11mShort => Some(Self::Cck11M(Short)),
            PlcpRate::Ofdm6m => Some(Self::Ofdm6M),
            PlcpRate::Ofdm9m => Some(Self::Ofdm9M),
            PlcpRate::Ofdm12m => Some(Self::Ofdm12M),
            PlcpRate::Ofdm18m => Some(Self::Ofdm18M),
            PlcpRate::Ofdm24m => Some(Self::Ofdm24M),
            PlcpRate::Ofdm36m => Some(Self::Ofdm36M),
            PlcpRate::Ofdm48m => Some(Self::Ofdm48M),
            PlcpRate::Ofdm54m => Some(Self::Ofdm54M),
            _ => None,
        }
    }

    /// The rate's `PLCP1%s.RATE` code (`wifi_phy_rate_t`): the number the
    /// backend's rate control and the receive descriptors carry.
    pub const fn code(self) -> U32<5> {
        self.plcp_rate().bits()
    }

    /// The power table's entry of the rate: its code's, which is below 16.
    pub fn power_entry(self) -> TxPowerEntry {
        const {
            let mut code = 16;
            while code < 32 {
                if let Ok(code) = U32::new(code)
                    && Self::from_code(code).is_some()
                {
                    panic!("a non-HT rate's code is below 16");
                }
                code += 1;
            }
        }
        TxPowerEntry::of_legacy(Index::of_number(U32::<4>::field::<0>(self.code().get())))
    }

    /// The non-HT rate of a rate code; an unknown or HT code has none.
    pub const fn from_code(code: U32<5>) -> Option<Self> {
        match PlcpRate::from_bits(code) {
            Some(rate) => Self::from_plcp_rate(rate),
            None => None,
        }
    }
}

/// Software-requested control exchange for one ordinary queue publication.
///
/// The queue PROTECTION word carries one request flag per mechanism: bit 30
/// requests a hardware-generated CTS addressed to this transmitter, bit 31 a
/// hardware-generated RTS addressed to the PPDU receiver.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MacTxProtection {
    #[default]
    None,
    CtsToSelf,
    RtsCts,
}

impl MacTxProtection {
    /// The request's `PROTECTION%s.SOFTWARE_CTS` value.
    const fn software_cts(self) -> protection::SoftwareCts {
        match self {
            Self::CtsToSelf => protection::SoftwareCts::Requested,
            Self::None | Self::RtsCts => protection::SoftwareCts::None,
        }
    }

    /// The request's `PROTECTION%s.SOFTWARE_RTS` value.
    const fn software_rts(self) -> protection::SoftwareRts {
        match self {
            Self::RtsCts => protection::SoftwareRts::Requested,
            Self::None | Self::CtsToSelf => protection::SoftwareRts::None,
        }
    }
}

/// Control frame associated with one queue publication.
///
/// `rate` and the power pair are always published in the queue's
/// LENGTH_CONTROL and power vectors, including when `protection` is `None`:
/// the recovered `mac_tx_set_len` writes the rate for every PPDU. The rate is
/// the transmit rate of the hardware-generated RTS or CTS-to-self when a
/// protection request is present. Duration/NAV values are generated by the
/// MAC from the programmed PPDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacTxControlFrame {
    pub protection: MacTxProtection,
    pub rate: MacLegacyRate,
    pub power_primary: TxPowerIndex,
    pub power_alternate: TxPowerIndex,
}

/// Response the MAC awaits after one legacy PPDU, published as the PLCP0
/// format selector.
///
/// SOURCE(esp32s31): complete `libpp[hal_mac_tx.o]::mac_tx_set_plcp0` derives
/// the selector from descriptor flags: a group-addressed frame (flag
/// `0x2`) keeps format zero; an individually addressed frame selects
/// `1 + bit19`, bit 19 marking the BlockAckReq built by
/// `libpp[pp.o]::ppFillAMPDUBar` (vendor-library BAR answer). HT A-MPDUs,
/// which are answered by a BlockAck as well, use format two.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MacLegacyTxResponse {
    /// A group-addressed frame: nothing answers it.
    None,
    /// An individually addressed frame answered by an ACK.
    #[default]
    Ack,
    /// A BlockAckReq answered by a BlockAck, which the MAC captures in the
    /// queue's BlockAck registers.
    BlockAck,
}

impl MacLegacyTxResponse {
    const fn plcp_format(self) -> PlcpFormat {
        match self {
            Self::None => control_n::PlcpFormat::NoResponse,
            Self::Ack => control_n::PlcpFormat::AckResponse,
            Self::BlockAck => control_n::PlcpFormat::BlockAckResponse,
        }
    }
}

/// The queue's part of every program: how long its chain may wait, its
/// priorities, how it contends, whose it is and the key entry its protected
/// frames are sealed under. Each value is its field's type, so a program is
/// whole when it is made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacTxQueueSettings {
    pub timeout: MacTxTimeout,
    /// The scheduler's priority, `CONFIG.SCHEDULER_PRIORITY`.
    pub scheduler_priority: Pti,
    /// The packet's PTI, the four lanes of `PTI%s`.
    pub packet_priority: Pti,
    pub priority_count: MacTxPtiCount,
    pub aifsn: MacAifsn,
    pub backoff: MacBackoff,
    pub interface: Interface,
    pub key: MacTxKey,
}

/// Semantic inputs for one bounded legacy queue publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacLegacyTxParameters {
    pub control: MacTxControlFrame,
    pub rate: MacLegacyRate,
    pub length: MacLegacyLength,
    pub data_power: TxPowerIndex,
    pub response: MacLegacyTxResponse,
    pub queue: MacTxQueueSettings,
}

/// The register program of one bounded legacy PPDU.
///
/// All register images are private. Higher layers can retain and inspect the
/// semantic values through accessors, but cannot publish or test raw PLCP
/// geometry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacLegacyTxProgram {
    parameters: MacLegacyTxParameters,
}

impl MacLegacyTxProgram {
    /// The legacy program of `parameters`, whose every value is its field's.
    pub const fn new(parameters: MacLegacyTxParameters) -> Self {
        Self { parameters }
    }
}

/// Reviewed MCS selector for one non-HE HT PPDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacHtMcs {
    Mcs0,
    Mcs1,
    Mcs2,
    Mcs3,
    Mcs4,
    Mcs5,
    Mcs6,
    Mcs7,
}

impl MacHtMcs {
    const fn signal_mcs(self) -> ht_signal::Mcs {
        match self {
            Self::Mcs0 => ht_signal::Mcs::Mcs0,
            Self::Mcs1 => ht_signal::Mcs::Mcs1,
            Self::Mcs2 => ht_signal::Mcs::Mcs2,
            Self::Mcs3 => ht_signal::Mcs::Mcs3,
            Self::Mcs4 => ht_signal::Mcs::Mcs4,
            Self::Mcs5 => ht_signal::Mcs::Mcs5,
            Self::Mcs6 => ht_signal::Mcs::Mcs6,
            Self::Mcs7 => ht_signal::Mcs::Mcs7,
        }
    }

    /// The MCS's `DATA_LENGTH%s.HT40_MCS` value: the same index.
    const fn ht40_mcs(self) -> data_length::Ht40Mcs {
        use data_length::Ht40Mcs;
        match self {
            Self::Mcs0 => Ht40Mcs::Mcs0,
            Self::Mcs1 => Ht40Mcs::Mcs1,
            Self::Mcs2 => Ht40Mcs::Mcs2,
            Self::Mcs3 => Ht40Mcs::Mcs3,
            Self::Mcs4 => Ht40Mcs::Mcs4,
            Self::Mcs5 => Ht40Mcs::Mcs5,
            Self::Mcs6 => Ht40Mcs::Mcs6,
            Self::Mcs7 => Ht40Mcs::Mcs7,
        }
    }
}

/// The PPDU's MPDUs: one, or an aggregate of its count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacHtTxFormat {
    SingleMpdu,
    Ampdu(MacTxDescriptorCount),
}

impl MacHtTxFormat {
    /// The descriptors of the PPDU.
    const fn descriptor_count(self) -> MacTxDescriptorCount {
        match self {
            Self::SingleMpdu => MacTxDescriptorCount::ONE,
            Self::Ampdu(count) => count,
        }
    }
}

/// Protocol-semantic rate selected for one non-HE HT PPDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacHtRate {
    pub mcs: MacHtMcs,
    pub guard_interval: GuardInterval,
    pub channel_width: HtChannelWidth,
}

impl MacHtRate {
    /// The power table's entry of the rate, either guard interval's:
    /// 16 + MCS ([`TxPowerEntry`]).
    pub fn power_entry(self) -> TxPowerEntry {
        TxPowerEntry::of_mcs(match self.mcs {
            MacHtMcs::Mcs0 => Index::constant::<0>(),
            MacHtMcs::Mcs1 => Index::constant::<1>(),
            MacHtMcs::Mcs2 => Index::constant::<2>(),
            MacHtMcs::Mcs3 => Index::constant::<3>(),
            MacHtMcs::Mcs4 => Index::constant::<4>(),
            MacHtMcs::Mcs5 => Index::constant::<5>(),
            MacHtMcs::Mcs6 => Index::constant::<6>(),
            MacHtMcs::Mcs7 => Index::constant::<7>(),
        })
    }

    const fn plcp_rate(self) -> PlcpRate {
        match (self.guard_interval, self.mcs) {
            (GuardInterval::Normal, MacHtMcs::Mcs0) => PlcpRate::HtLongMcs0,
            (GuardInterval::Normal, MacHtMcs::Mcs1) => PlcpRate::HtLongMcs1,
            (GuardInterval::Normal, MacHtMcs::Mcs2) => PlcpRate::HtLongMcs2,
            (GuardInterval::Normal, MacHtMcs::Mcs3) => PlcpRate::HtLongMcs3,
            (GuardInterval::Normal, MacHtMcs::Mcs4) => PlcpRate::HtLongMcs4,
            (GuardInterval::Normal, MacHtMcs::Mcs5) => PlcpRate::HtLongMcs5,
            (GuardInterval::Normal, MacHtMcs::Mcs6) => PlcpRate::HtLongMcs6,
            (GuardInterval::Normal, MacHtMcs::Mcs7) => PlcpRate::HtLongMcs7,
            (GuardInterval::Short, MacHtMcs::Mcs0) => PlcpRate::HtShortMcs0,
            (GuardInterval::Short, MacHtMcs::Mcs1) => PlcpRate::HtShortMcs1,
            (GuardInterval::Short, MacHtMcs::Mcs2) => PlcpRate::HtShortMcs2,
            (GuardInterval::Short, MacHtMcs::Mcs3) => PlcpRate::HtShortMcs3,
            (GuardInterval::Short, MacHtMcs::Mcs4) => PlcpRate::HtShortMcs4,
            (GuardInterval::Short, MacHtMcs::Mcs5) => PlcpRate::HtShortMcs5,
            (GuardInterval::Short, MacHtMcs::Mcs6) => PlcpRate::HtShortMcs6,
            (GuardInterval::Short, MacHtMcs::Mcs7) => PlcpRate::HtShortMcs7,
        }
    }
}

/// Semantic inputs for one bounded HT queue publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacHtTxParameters {
    pub control: MacTxControlFrame,
    pub rate: MacHtRate,
    pub format: MacHtTxFormat,
    pub length: MacHtLength,
    pub data_power_primary: TxPowerIndex,
    pub data_power_alternate: TxPowerIndex,
    pub minimum_mpdu_length: MacMinimumMpduLength,
    pub txop: Txop,
    pub queue: MacTxQueueSettings,
}

/// The register program of one bounded HT PPDU.
///
/// Whole queue-vector words and their field geometry remain private. Higher
/// layers select only protocol-semantic values and bind them to a prepared DMA
/// authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacHtTxProgram {
    parameters: MacHtTxParameters,
}

impl MacHtTxProgram {
    /// The HT program of `parameters`, whose every value is its field's.
    pub const fn new(parameters: MacHtTxParameters) -> Self {
        Self { parameters }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacHeMcs {
    Mcs0,
    Mcs1,
    Mcs2,
    Mcs3,
    Mcs4,
    Mcs5,
    Mcs6,
    Mcs7,
    Mcs8,
    Mcs9,
}

impl MacHeMcs {
    const fn signal_mcs(self) -> he_su_signal_a1::Mcs {
        match self {
            Self::Mcs0 => he_su_signal_a1::Mcs::Mcs0,
            Self::Mcs1 => he_su_signal_a1::Mcs::Mcs1,
            Self::Mcs2 => he_su_signal_a1::Mcs::Mcs2,
            Self::Mcs3 => he_su_signal_a1::Mcs::Mcs3,
            Self::Mcs4 => he_su_signal_a1::Mcs::Mcs4,
            Self::Mcs5 => he_su_signal_a1::Mcs::Mcs5,
            Self::Mcs6 => he_su_signal_a1::Mcs::Mcs6,
            Self::Mcs7 => he_su_signal_a1::Mcs::Mcs7,
            Self::Mcs8 => he_su_signal_a1::Mcs::Mcs8,
            Self::Mcs9 => he_su_signal_a1::Mcs::Mcs9,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacHeRate {
    pub mcs: MacHeMcs,
    pub guard_interval_and_ltf: GiLtf,
    pub fec_coding: FecCoding,
    pub dcm: MacHeDcm,
}

impl MacHeRate {
    /// The power table's entry of the rate: 16 + MCS ([`TxPowerEntry`]).
    pub fn power_entry(self) -> TxPowerEntry {
        TxPowerEntry::of_mcs(match self.mcs {
            MacHeMcs::Mcs0 => Index::constant::<0>(),
            MacHeMcs::Mcs1 => Index::constant::<1>(),
            MacHeMcs::Mcs2 => Index::constant::<2>(),
            MacHeMcs::Mcs3 => Index::constant::<3>(),
            MacHeMcs::Mcs4 => Index::constant::<4>(),
            MacHeMcs::Mcs5 => Index::constant::<5>(),
            MacHeMcs::Mcs6 => Index::constant::<6>(),
            MacHeMcs::Mcs7 => Index::constant::<7>(),
            MacHeMcs::Mcs8 => Index::constant::<8>(),
            MacHeMcs::Mcs9 => Index::constant::<9>(),
        })
    }

    const fn plcp_rate(self) -> PlcpRate {
        match self.mcs {
            MacHeMcs::Mcs0 => PlcpRate::HeMcs0,
            MacHeMcs::Mcs1 => PlcpRate::HeMcs1,
            MacHeMcs::Mcs2 => PlcpRate::HeMcs2,
            MacHeMcs::Mcs3 => PlcpRate::HeMcs3,
            MacHeMcs::Mcs4 => PlcpRate::HeMcs4,
            MacHeMcs::Mcs5 => PlcpRate::HeMcs5,
            MacHeMcs::Mcs6 => PlcpRate::HeMcs6,
            MacHeMcs::Mcs7 => PlcpRate::HeMcs7,
            MacHeMcs::Mcs8 => PlcpRate::HeMcs8,
            MacHeMcs::Mcs9 => PlcpRate::HeMcs9,
        }
    }
}

/// The PPDU's MPDUs: one, or an aggregate of its count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacHeTxFormat {
    Smpdu,
    Ampdu(MacTxDescriptorCount),
}

impl MacHeTxFormat {
    /// The descriptors of the PPDU.
    const fn descriptor_count(self) -> MacTxDescriptorCount {
        match self {
            Self::Smpdu => MacTxDescriptorCount::ONE,
            Self::Ampdu(count) => count,
        }
    }
}

/// Semantic inputs for one bounded HE SU queue publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacHeTxParameters {
    pub control: MacTxControlFrame,
    pub rate: MacHeRate,
    pub format: MacHeTxFormat,
    pub apep_length: MacHeApepLength,
    pub bss_color: MacHeBssColor,
    pub spatial_reuse: MacHeSpatialReuse,
    pub software_he_control: Option<u32>,
    pub data_power_primary: TxPowerIndex,
    pub data_power_alternate: TxPowerIndex,
    pub minimum_mpdu_length: MacMinimumMpduLength,
    pub queue: MacTxQueueSettings,
}

/// The register program of one bounded HE SU PPDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacHeTxProgram {
    parameters: MacHeTxParameters,
}

impl MacHeTxProgram {
    /// The HE program of `parameters`, whose every value is its field's.
    pub const fn new(parameters: MacHeTxParameters) -> Self {
        Self { parameters }
    }
}

/// Whether a transmission was ordinary or part of a hardware Trigger-based
/// flow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacTxFlow {
    Ordinary,
    TriggerBased,
}

/// A completion's detail, by the dictionary that its status chooses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacTxDetail<D> {
    /// A detail the register model names.
    Named(D),
    /// One it does not name, which each status's own handler of the vendor
    /// takes in its own way.
    Unnamed(U32<{ primary::DETAIL_WIDTH }>),
}

/// How a queue's transmission ended, as its result word says it: the status,
/// and the detail of a status that has a dictionary for it.
///
/// SOURCE(esp32s31): `BLOB_LMAC_TX_COMPLETE_STATUS_DISPATCH_20261221`,
/// `BLOB_LMAC_TX_COMPLETE_DETAIL_DISPATCH_20261221`: the vendor reads the
/// detail of these two statuses alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacTxCompletionStatus {
    /// The frame exchange succeeded.
    Success,
    /// The protection exchange failed.
    RtsError(MacTxDetail<RtsErrorDetail>),
    /// No CTS answered the protection frame.
    CtsTimeout,
    /// The transmission failed.
    TxError(MacTxDetail<TxErrorDetail>),
    /// No acknowledgement answered the frame.
    AckTimeout,
    /// A status the model does not name: 3 or above 5, which end in the
    /// vendor's assertion. The hardware must not give it; the bits are kept
    /// for the diagnostic record.
    Unnamed {
        status: U32<{ primary::STATUS_WIDTH }>,
        detail: U32<{ primary::DETAIL_WIDTH }>,
    },
}

impl MacTxCompletionStatus {
    /// What the result word's two fields say.
    const fn observed(
        status: U32<{ primary::STATUS_WIDTH }>,
        detail: U32<{ primary::DETAIL_WIDTH }>,
    ) -> Self {
        match TxCompletionStatus::from_bits(status) {
            Some(TxCompletionStatus::Success) => Self::Success,
            Some(TxCompletionStatus::RtsError) => {
                Self::RtsError(match RtsErrorDetail::from_bits(detail) {
                    Some(named) => MacTxDetail::Named(named),
                    None => MacTxDetail::Unnamed(detail),
                })
            }
            Some(TxCompletionStatus::CtsTimeout) => Self::CtsTimeout,
            Some(TxCompletionStatus::TxError) => {
                Self::TxError(match TxErrorDetail::from_bits(detail) {
                    Some(named) => MacTxDetail::Named(named),
                    None => MacTxDetail::Unnamed(detail),
                })
            }
            Some(TxCompletionStatus::AckTimeout) => Self::AckTimeout,
            None => Self::Unnamed { status, detail },
        }
    }
}

/// The code of the signal-to-noise ratio the MAC measured on the response
/// to a frame, as the queue's result word holds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacAckSnr(u8);

impl MacAckSnr {
    /// The code of `bits`.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn from_bits_model(bits: u8) -> Self {
        Self(bits)
    }

    /// The code's bits.
    pub const fn bits(self) -> u8 {
        self.0
    }
}

/// What the MAC says of a queue's completion. It goes by value, as one report a
/// chain does: made here once and read by the chain's settlement at once.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacTxCompletionObservation {
    status: MacTxCompletionStatus,
    /// This queue completed as part of a hardware Trigger-based transmit flow.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_mac_tx.o]::hal_mac_get_txq_in_trig_flow_state` and
    /// `libpp[lmac.o]::lmacProcessTxComplete`. The first returns
    /// `QUEUE_STATE[31:24]` as one bitmap; the completion dispatcher selects
    /// the completed queue's bit.
    flow: MacTxFlow,
    trigger_based_packet_count: u8,
    last_transmission: MacTxFlow,
    secondary_trigger_based_packet_count: u8,
    ack_snr: MacAckSnr,
}

impl MacTxCompletionObservation {
    pub const fn status(self) -> MacTxCompletionStatus {
        self.status
    }

    /// Whether the queue completed within a hardware Trigger-based flow.
    pub const fn flow(self) -> MacTxFlow {
        self.flow
    }

    pub const fn trigger_based_packet_count(self) -> u8 {
        self.trigger_based_packet_count
    }

    /// Whether the last transmission was trigger-based: its result is then
    /// the alternate result word's.
    pub const fn last_transmission(self) -> MacTxFlow {
        self.last_transmission
    }

    pub const fn secondary_trigger_based_packet_count(self) -> u8 {
        self.secondary_trigger_based_packet_count
    }

    /// The response's signal-to-noise ratio.
    pub const fn ack_snr(self) -> MacAckSnr {
        self.ack_snr
    }

    /// Construct a semantic completion supplied by a native hardware model.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn new_model(status: MacTxCompletionStatus) -> Self {
        Self {
            status,
            flow: MacTxFlow::Ordinary,
            trigger_based_packet_count: 0,
            last_transmission: MacTxFlow::Ordinary,
            secondary_trigger_based_packet_count: 0,
            ack_snr: MacAckSnr(0),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub const fn with_ack_snr_model(mut self, ack_snr: MacAckSnr) -> Self {
        self.ack_snr = ack_snr;
        self
    }
}

/// The BlockAck that a completed queue captured.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacTxBlockAck {
    /// The Starting Sequence Number.
    pub starting_sequence: U32<{ tx_block_ack_control_sequence_q0::STARTING_SEQUENCE_WIDTH }>,
    /// The bitmap, its first MPDU in the lowest bit.
    pub bitmap: u64,
}

/// The completion of a PPDU that asks for a BlockAck, taken with it. By value for
/// the same reason as [`MacTxCompletionObservation`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacTxBlockAckCompletion {
    pub tx: MacTxCompletionObservation,
    /// None where the MAC says that none came: its words then hold an earlier
    /// one's, since no completion clears them. The transmission's own status
    /// does not say it.
    pub block_ack: Option<MacTxBlockAck>,
}

/// The fixed settle of a queue's abort, between forcing CCA and the
/// queue's detach.
///
/// SOURCE(esp32s31): complete `libpp[lmac.o]::lmacStopTransmit` (`PROMOTED_LMAC_TX`)
/// forces CCA to three and delays 16 us before it samples VALID.
pub const MAC_TX_ABORT_SETTLE: oer_portable_time_contracts_settle::SettleLimit =
    oer_portable_time_contracts_settle::SettleLimit::constant::<16>();

/// How one queue's abort ([`Mac::abort_mac_tx`]) ended.
#[derive(Debug, Eq, PartialEq)]
pub enum MacTxAbortOutcome<T> {
    /// VALID was already clear: the MAC took the PPDU before CCA was forced.
    /// The queue keeps its descriptors; only its own completion ends them.
    OnAir,
    /// The queue was valid and is disabled; the callback consumed the proof.
    Aborted(T),
}

/// Proof that an abort disabled one queue while it was still valid, so the
/// queue no longer owns its TX chain.
///
/// It borrows the register owner and is made only by [`Mac::abort_mac_tx`]. It carries no
/// descriptor address: the abort reads none back to decide.
pub struct MacTxQueueAborted<'registers> {
    _registers: PhantomData<&'registers mut ()>,
}

impl MacTxQueueAborted<'_> {
    const fn new() -> Self {
        Self {
            _registers: PhantomData,
        }
    }
}

/// One read of what ended on the ordinary queues: the completions of all
/// four, then their collisions and their timeout edges ([`Mac::mac_tx_ends`]).
/// Reading acknowledges nothing.
#[derive(Debug, Eq, PartialEq)]
pub struct MacTxEnds {
    completed: Set<MacTxQueueIndex>,
    collided: Set<MacTxQueueIndex>,
    timed_out: Set<MacTxQueueIndex>,
}

/// What a read found on one queue: the right to the atom that takes it.
#[derive(Debug, Eq, PartialEq)]
pub enum MacTxEnd {
    /// Its completion rose.
    Completed(MacTxCompleted),
    /// It came to the air in one slot with a queue of a lower number, which went, and has no
    /// completion.
    Collided(MacTxCollided),
    /// Its timeout edge rose and no completion.
    TimedOut(MacTxTimedOut),
}

/// A queue whose completion was read risen.
#[derive(Debug, Eq, PartialEq)]
pub struct MacTxCompleted {
    queue: MacTxQueueIndex,
}

/// A queue whose collision was read risen: it holds its chain and does not send it
/// ([`Mac::take_collided_mac_tx`]).
#[derive(Debug, Eq, PartialEq)]
pub struct MacTxCollided {
    queue: MacTxQueueIndex,
}

/// A queue whose timeout edge was read risen.
#[derive(Debug, Eq, PartialEq)]
pub struct MacTxTimedOut {
    queue: MacTxQueueIndex,
}

impl MacTxEnds {
    /// What ended on `queue`, given once; `None`: nothing did.
    pub fn take(&mut self, queue: MacTxQueueIndex) -> Option<MacTxEnd> {
        let of_queue = queue.set();
        if self.completed.includes(of_queue) {
            self.completed = self.completed.without(of_queue);
            Some(MacTxEnd::Completed(MacTxCompleted { queue }))
        } else if self.collided.includes(of_queue) {
            self.collided = self.collided.without(of_queue);
            Some(MacTxEnd::Collided(MacTxCollided { queue }))
        } else if self.timed_out.includes(of_queue) {
            self.timed_out = self.timed_out.without(of_queue);
            Some(MacTxEnd::TimedOut(MacTxTimedOut { queue }))
        } else {
            None
        }
    }
}

/// A bit of a word stored whole.
const ZERO: U32<1> = U32::ZERO;
const ONE: U32<1> = U32::constant::<1>();

impl<P: Placement> Mac<P> {
    /// Sample one ordinary queue without acknowledging or changing it.
    pub fn ordinary_tx_queue_snapshot(&self, queue: MacTxQueueIndex) -> MacOrdinaryTxQueueSnapshot {
        let bank = queue.bank();
        let control = self.tx_queue_control.read_control_n(bank);
        let power = self.tx_queue_vector.read_power(bank);
        let common = &self.tx_common;
        MacOrdinaryTxQueueSnapshot {
            power_codes: MacTxPowerCodes {
                data_primary: TxPowerIndex::of_code(power.data_primary()),
                data_alternate: TxPowerIndex::of_code(power.data_alternate()),
                rts_primary: TxPowerIndex::of_code(power.rts_primary()),
                rts_alternate: TxPowerIndex::of_code(power.rts_alternate()),
            },
            mac_active_state: self.control.read_control().active_state(),
            hang: self.hang_statistics(),
            ownership: match (control.enable(), control.valid()) {
                (false, false) => MacTxQueueOwnership::Idle,
                (true, false) => MacTxQueueOwnership::Enabled,
                (false, true) => MacTxQueueOwnership::Valid,
                (true, true) => MacTxQueueOwnership::Published,
            },
            pending: MacTxQueuePending(Set::of_present([
                (
                    queue::completion_pending(common, queue),
                    ResultEvent::Completion,
                ),
                (queue::timeout_pending(common, queue), ResultEvent::Timeout),
                (
                    queue::collision_pending(common, queue),
                    ResultEvent::Collision,
                ),
            ])),
        }
    }

    /// Execute complete `hal_set_tx_pti` over one bounded logical queue.
    pub fn set_tx_pti(&mut self, queue: MacTxQueueIndex, program: MacTxPtiProgram) {
        let bank = queue.bank();
        self.tx_queue_control.modify_config(bank, |w| {
            w.set_scheduler_priority(program.scheduler_priority.field());
        });
        let vectors = &mut self.tx_queue_vector;
        vectors.modify_pti(bank, |w| {
            w.set_pti_2(program.pti_2.field());
        });
        vectors.modify_pti(bank, |w| {
            w.set_pti_1(program.pti_1.field());
        });
        vectors.modify_pti(bank, |w| {
            w.set_pti_0(program.pti_0.field());
        });
        vectors.modify_pti(bank, |w| {
            w.set_pti_3(program.pti_3.field());
        });
        vectors.modify_pti(bank, |w| {
            w.set_count(program.count.field());
        });
    }

    /// Take the HE threshold off every queue, in the queues' order; what it
    /// counts in octets stays.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_mac_ctl.o]::hal_he_disable_rts_threshold`; it does not clear a
    /// software RTS request.
    pub fn disable_he_rts_threshold(&mut self) {
        for queue in MacTxQueueIndex::ALL {
            self.tx_queue_vector
                .modify_he_rts_control(queue.bank(), |w| {
                    w.set_he_rts_disabled();
                });
        }
    }

    /// `hal_mac_tx_config_timeout`: the queue's timeout, before any vector
    /// write.
    ///
    /// SOURCE(esp32s31): complete hal_mac_tx_config_timeout. This precedes every
    /// vector write in the recovered libpp[lmac.o]::lmacSetTxFrame parent.
    fn write_mac_tx_timeout(
        &mut self,
        queue: MacTxQueueIndex,
        timeout: U32<{ crate::registers::config::TIMEOUT_WIDTH }>,
    ) {
        self.tx_queue_control.modify_config(queue.bank(), |w| {
            w.set_timeout(timeout);
        });
    }

    /// The prepared CONTROL%s image of `mac_tx_set_plcp0`, stored whole and not read before:
    /// the descriptor head's low address bits, the vendor's constant two
    /// and set bit 22, and the PLCP format; ENABLE, VALID and the other
    /// opaque lanes zero. The software RTS request is then cleared through
    /// one fresh-read protection update.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_mac_tx.o]::mac_tx_set_plcp0`.
    fn publish_prepared_control<M: DmaWindow>(
        &mut self,
        queue: MacTxQueueIndex,
        descriptor_head: DmaRef<WifiTxDmaDescriptor<M>>,
        plcp_format: PlcpFormat,
    ) where
        P: Reaches<M>,
    {
        self.tx_queue_control.store_control_n(
            queue.bank(),
            control_n::Whole {
                descriptor_address_low: descriptor_head,
                bits_20_21_opaque: U32::constant::<2>(),
                bit_22_opaque: ONE,
                bit_23_opaque: ZERO,
                plcp_format: plcp_format.into(),
                bits_27_29_opaque: U32::ZERO,
                valid: ZERO,
                enable: ZERO,
            },
        );
        queue::clear_software_rts(&mut self.tx_queue_control, queue);
    }

    /// The PLCP1%s image, stored whole (complete `mac_tx_set_plcp1`).
    fn publish_plcp1(&mut self, queue: MacTxQueueIndex, plcp1: Plcp1) {
        self.tx_queue_vector.store_plcp1(
            queue.bank(),
            plcp1::Whole {
                legacy_signal: plcp1.legacy_signal,
                rate: plcp1.rate.into(),
                key_entry_index: plcp1.key_entry_index,
                bssid_select: interface_bssid_select(plcp1.interface),
                vector_format: plcp1.vector_format.into(),
                high_control_28: ZERO,
                cbw40: plcp1.channel_width,
                high_control_31_30: U32::ZERO,
            },
        );
    }

    /// The parent's independent PTI-low edge.
    fn set_txop(&mut self, queue: MacTxQueueIndex, txop: Txop) {
        self.tx_queue_vector.modify_pti(queue.bank(), |w| {
            w.set_txop(txop);
        });
    }

    /// LENGTH_CONTROL%s stored whole (complete `mac_tx_set_len`): the TX/RX queue antenna
    /// enable, the control-frame rate and the HT20 EOF count.
    fn publish_length_control(
        &mut self,
        queue: MacTxQueueIndex,
        rts_rate: RtsRate,
        ht20_eof_count: U32<{ crate::registers::length_control::HT20_EOF_COUNT_WIDTH }>,
    ) {
        self.tx_queue_vector.store_length_control(
            queue.bank(),
            length_control::Whole {
                txrx_queue_antenna_last: ZERO,
                txrx_queue_antenna_value: ZERO,
                txrx_queue_antenna_enable: ONE,
                tx_queue_antenna_last: ZERO,
                tx_queue_antenna_value: ZERO,
                tx_queue_antenna_enable: ZERO,
                rts_rate: rts_rate.into(),
                bits_14_21_opaque: 0,
                ht20_eof_count,
                ht20_txop_count: U32::ZERO,
                txop_list_select: TxopListSelect::List0,
                bits_30_31_opaque: U32::ZERO,
            },
        );
    }

    /// POWER%s stored whole (complete `hal_mac_tx_set_ppdu`).
    fn publish_power(
        &mut self,
        queue: MacTxQueueIndex,
        data_primary: TxPowerIndex,
        data_alternate: TxPowerIndex,
        control: MacTxControlFrame,
    ) {
        self.tx_queue_vector.store_power(
            queue.bank(),
            power::Whole {
                data_primary: data_primary.code(),
                data_alternate: data_alternate.code(),
                rts_primary: control.power_primary.code(),
                rts_alternate: control.power_alternate.code(),
            },
        );
    }

    /// SOURCE(esp32s31): complete
    /// `libpp[hal_mac.o]::mac_tx_set_pti` and
    /// `libpp[hal_coex.o]::hal_set_tx_pti`. The scheduler
    /// priority in CONFIG is the unsigned minimum of the packet PTI and
    /// coexistence event-one PTI. The four packet lanes retain the original
    /// packet PTI, so these values must not be collapsed into one field.
    /// Each field is intentionally a separate fresh-read RMW and must not
    /// be coalesced.
    fn publish_packet_pti(&mut self, queue: MacTxQueueIndex, settings: MacTxQueueSettings) {
        let bank = queue.bank();
        self.tx_queue_control.modify_config(bank, |w| {
            w.set_scheduler_priority(settings.scheduler_priority.field());
        });
        let vectors = &mut self.tx_queue_vector;
        let packet = settings.packet_priority.field();
        vectors.modify_pti(bank, |w| {
            w.set_pti_2(packet);
        });
        vectors.modify_pti(bank, |w| {
            w.set_pti_1(packet);
        });
        vectors.modify_pti(bank, |w| {
            w.set_pti_0(packet);
        });
        vectors.modify_pti(bank, |w| {
            w.set_pti_3(packet);
        });
        vectors.modify_pti(bank, |w| {
            w.set_count(settings.priority_count.field());
        });
    }

    /// Publish the complete legacy responsibility of vendor
    /// `libpp[hal_mac_tx.o]::hal_mac_tx_set_ppdu` for one already-idle ordinary queue.
    fn program_legacy_mac_tx_ppdu<M: DmaWindow>(
        &mut self,
        queue: MacTxQueueIndex,
        head: DmaRef<WifiTxDmaDescriptor<M>>,
        program: MacLegacyTxProgram,
    ) where
        P: Reaches<M>,
    {
        let parameters = program.parameters;
        self.publish_prepared_control(queue, head, parameters.response.plcp_format());
        self.publish_plcp1(
            queue,
            Plcp1 {
                legacy_signal: parameters.length.field(),
                rate: parameters.rate.plcp_rate(),
                key_entry_index: parameters.queue.key.field(),
                interface: parameters.queue.interface,
                vector_format: plcp1::VectorFormat::Legacy,
                channel_width: HtChannelWidth::Mhz20,
            },
        );
        self.clear_he_trigger_based_queue(queue);
        // The parent's independent PTI-low edge; a legacy PPDU holds no TXOP.
        self.set_txop(queue, Txop::None);
        self.publish_length_control(
            queue,
            parameters.control.rate.rts_rate(),
            U32::constant::<1>(),
        );
        // `mac_tx_set_txop_q` of a queue without a granted TXOP slot: the
        // slot `lmacInitAc` leaves (and `lmacReleaseTxopQueue` restores)
        // clears the TXOP count through one fresh-read update.
        self.tx_queue_vector
            .modify_length_control(queue.bank(), |w| {
                w.set_ht20_txop_count(U32::constant::<0>());
            });
        // A legacy PPDU has no alternate data power: code zero.
        self.publish_power(
            queue,
            parameters.data_power,
            TxPowerIndex::of_code(0),
            parameters.control,
        );
        self.publish_packet_pti(queue, parameters.queue);
    }

    /// Publish the complete non-HE HT responsibility of vendor
    /// `libpp[hal_mac_tx.o]::hal_mac_tx_set_ppdu` for one already-idle ordinary queue.
    ///
    /// An HT PPDU has two vector words more than a non-HT one and three edges of
    /// the descriptor counts.
    fn program_ht_mac_tx_ppdu<M: DmaWindow>(
        &mut self,
        queue: MacTxQueueIndex,
        head: DmaRef<WifiTxDmaDescriptor<M>>,
        program: MacHtTxProgram,
    ) where
        P: Reaches<M>,
    {
        let parameters = program.parameters;

        let bank = queue.bank();
        self.publish_prepared_control(
            queue,
            head,
            match parameters.format {
                MacHtTxFormat::SingleMpdu => control_n::PlcpFormat::HtSingleMpdu,
                MacHtTxFormat::Ampdu(_) => control_n::PlcpFormat::HtAmpdu,
            },
        );
        self.publish_plcp1(
            queue,
            Plcp1 {
                legacy_signal: U32::constant::<0>(),
                rate: parameters.rate.plcp_rate(),
                key_entry_index: parameters.queue.key.field(),
                interface: parameters.queue.interface,
                vector_format: plcp1::VectorFormat::Ht,
                channel_width: parameters.rate.channel_width,
            },
        );
        self.clear_he_trigger_based_queue(queue);

        // The parent owns this independent PTI-low edge. `mac_tx_set_pti`
        // follows later and intentionally preserves it while updating the
        // four PTI lanes and the count.
        self.set_txop(queue, parameters.txop);

        // The bounded HT branch enters `mac_tx_set_htsig` here. It publishes
        // HT-SIG (stored whole), the
        // three descriptor-count edges, the three negotiated minimum-MPDU
        // spacing edges and the two length words.
        let vectors = &mut self.tx_queue_vector;
        vectors.store_ht_signal(
            bank,
            ht_signal::Whole {
                mcs: parameters.rate.mcs.signal_mcs().into(),
                cbw40: parameters.rate.channel_width,
                length: parameters.length.get(),
                smoothing: ONE,
                not_sounding: ht_signal::NotSounding::NotSounding,
                required_one: ONE,
                aggregation: match parameters.format {
                    MacHtTxFormat::SingleMpdu => ZERO,
                    MacHtTxFormat::Ampdu(_) => ONE,
                },
                stbc: ht_signal::Stbc::None.into(),
                fec_coding: FecCoding::Bcc,
                short_gi: parameters.rate.guard_interval,
            },
        );
        let count = parameters.format.descriptor_count().field();
        vectors.modify_ht_descriptor_counts(bank, |w| {
            w.set_descriptor_count_a(count);
        });
        vectors.modify_ht_descriptor_counts(bank, |w| {
            w.set_descriptor_count_b(count);
        });
        vectors.modify_ht_descriptor_counts(bank, |w| {
            w.set_descriptor_count_a_copy(count);
        });

        let spacing = parameters.minimum_mpdu_length.ht_field();
        let control_bank = &mut self.tx_queue_control;
        control_bank.modify_protection(bank, |w| {
            w.set_minimum_mpdu_length_cbw20(spacing);
        });
        control_bank.modify_protection(bank, |w| {
            w.set_minimum_mpdu_length_cbw40(spacing);
        });
        control_bank.modify_protection(bank, |w| {
            w.set_minimum_mpdu_length_cbw80(spacing);
        });

        let entry_class = match parameters.format {
            MacHtTxFormat::SingleMpdu => U32::constant::<0>(),
            MacHtTxFormat::Ampdu(_) => U32::constant::<1>(),
        };
        self.publish_length_control(queue, parameters.control.rate.rts_rate(), entry_class);
        // DATA_LENGTH%s stored whole (complete `mac_tx_set_len`).
        self.tx_queue_vector.store_data_length(
            bank,
            data_length::Whole {
                ht40_length: parameters.length.ht40_field(),
                bits_19_21_opaque: U32::ZERO,
                ht40_eof_count: entry_class,
                ht40_txop_count: U32::ZERO,
                ht40_mcs: parameters.rate.mcs.ht40_mcs().into(),
            },
        );
        self.publish_power(
            queue,
            parameters.data_power_primary,
            parameters.data_power_alternate,
            parameters.control,
        );
        self.publish_packet_pti(queue, parameters.queue);
    }

    /// Publish the complete HE SU responsibility of vendor
    /// `libpp[hal_mac_tx.o]::hal_mac_tx_set_ppdu` for one already-idle ordinary queue.
    ///
    /// HE has vector words of its own and leaves the non-HE DATA_LENGTH alone.
    fn program_he_mac_tx_ppdu<M: DmaWindow>(
        &mut self,
        queue: MacTxQueueIndex,
        head: DmaRef<WifiTxDmaDescriptor<M>>,
        program: MacHeTxProgram,
    ) where
        P: Reaches<M>,
    {
        let parameters = program.parameters;
        let bank = queue.bank();
        self.publish_prepared_control(
            queue,
            head,
            match parameters.format {
                MacHeTxFormat::Smpdu => control_n::PlcpFormat::HeSmpdu,
                MacHeTxFormat::Ampdu(_) => control_n::PlcpFormat::HeAmpdu,
            },
        );
        self.publish_plcp1(
            queue,
            Plcp1 {
                legacy_signal: U32::constant::<0>(),
                rate: parameters.rate.plcp_rate(),
                key_entry_index: parameters.queue.key.field(),
                interface: parameters.queue.interface,
                vector_format: plcp1::VectorFormat::He,
                channel_width: HtChannelWidth::Mhz20,
            },
        );
        self.clear_he_trigger_based_queue(queue);
        // The parent's independent PTI-low edge; this SU profile holds no
        // TXOP.
        self.set_txop(queue, Txop::None);

        // SOURCE(esp32s31): complete libpp[hal_mac_tx.o]::mac_tx_set_hesig stores A1
        // then A2/length, each whole, before publishing the descriptor counts.
        let vectors = &mut self.tx_queue_vector;
        vectors.store_he_su_signal_a1(
            bank,
            he_su_signal_a1::Whole {
                format: he_su_signal_a1::Format::HeSu,
                beam_change: ONE,
                uplink: he_su_signal_a1::Uplink::Uplink,
                mcs: parameters.rate.mcs.signal_mcs().into(),
                dcm: parameters.rate.dcm.field(),
                bss_color: parameters.bss_color.field(),
                vector_required_14: ONE,
                spatial_reuse: parameters.spatial_reuse.field(),
                bandwidth: he_su_signal_a1::Bandwidth::Mhz20.into(),
                gi_ltf: parameters.rate.guard_interval_and_ltf,
                nsts_and_midamble_periodicity:
                    he_su_signal_a1::NstsAndMidamblePeriodicity::OneStreamNoMidamble.into(),
                vector_required_high: U32::constant::<0x3f>(),
            },
        );
        vectors.store_he_su_signal_a2_length(
            bank,
            he_su_signal_a2_length::Whole {
                control_required_0: ONE,
                fec_coding: parameters.rate.fec_coding,
                control_required_2: ONE,
                bits_3_4_opaque: U32::ZERO,
                // SOURCE(esp32s31): BLOB_LIBPP_HE_SU_A2_METADATA_COPY_20261108. The
                // vendor formatter copies TX metadata head bits 26:25 and 28
                // here and keeps bit 8 set unless head bits 27:25 are 0b100;
                // every ordinary vendor TX path clears those head bits, so an
                // ordinary frame carries zero and bit 8. Their meaning is not
                // established.
                bits_5_7_opaque: U32::ZERO,
                control_required_8: ONE,
                bit_9_opaque: ZERO,
                descriptor_class_match: ZERO,
                apep_length: parameters.apep_length.get(),
                bit_27_opaque: ZERO,
                ampdu_length_valid: match parameters.format {
                    MacHeTxFormat::Smpdu => ZERO,
                    MacHeTxFormat::Ampdu(_) => ONE,
                },
                bits_29_31_opaque: U32::ZERO,
            },
        );
        // Unlike HT's three fresh-read edges, the HE leaf writes all three
        // descriptor counts in one store of the whole word.
        let count = parameters.format.descriptor_count().field();
        vectors.store_ht_descriptor_counts(
            bank,
            ht_descriptor_counts::Whole {
                descriptor_count_a: count,
                descriptor_count_b: count,
                descriptor_count_a_copy: count,
                bit_21_opaque: ZERO,
                bits_22_31_opaque: U32::ZERO,
            },
        );
        // SOURCE(esp32s31): complete libpp[hal_mac_tx.o]::mac_tx_set_hesig then replaces the three finite
        // channel-width minimum-MPDU lanes and clears software CTS in one
        // fresh-read update that keeps only software RTS.
        let spacing = parameters.minimum_mpdu_length.field();
        self.tx_queue_control.modify_protection(bank, |w| {
            w.set_minimum_mpdu_length_cbw20(spacing)
                .set_minimum_mpdu_length_cbw40(spacing)
                .set_minimum_mpdu_length_cbw80(spacing)
                .set_software_cts(protection::SoftwareCts::None);
        });

        // HE reaches mac_tx_set_len for LENGTH_CONTROL, but its flag-bit-31
        // branch intentionally skips the non-HE DATA_LENGTH register.
        self.publish_length_control(
            queue,
            parameters.control.rate.rts_rate(),
            U32::constant::<1>(),
        );
        // SOURCE(esp32s31): complete `libpp[hal_mac_tx.o]::hal_mac_tx_set_ppdu` calls complete
        // `libpp[hal_mac_ctl.o]::hal_he_set_htc` immediately after
        // `libpp[hal_mac_tx.o]::mac_tx_set_hesig`. That leaf always publishes the complete word,
        // then sets or clears bit 28 through a fresh-read RMW. A missing
        // software image is not "no HE-Control": it deliberately leaves the
        // hardware-generated BSR path selected.
        let (he_control, software_he_control_enabled) = parameters
            .software_he_control
            .map_or((0, false), |image| (image, true));
        let vectors = &mut self.tx_queue_vector;
        vectors.store_he_control(bank, he_control::Whole { value: he_control });
        vectors.modify_he_control_config(bank, |w| {
            w.assign_software_he_control_enable(software_he_control_enabled);
        });
        // The complete parent selects and publishes the data/RTS power pair
        // only after the HE-Control leaf returns.
        self.publish_power(
            queue,
            parameters.data_power_primary,
            parameters.data_power_alternate,
            parameters.control,
        );
        self.publish_packet_pti(queue, parameters.queue);
    }

    /// What ended on the ordinary queues: `COMPLETE_STATE` read once, then
    /// `QUEUE_STATE` once.
    pub fn mac_tx_ends(&self) -> MacTxEnds {
        let common = &self.tx_common;
        let completed = queue::completed(common);
        let [collided, timed_out] = queue::not_sent(common);
        MacTxEnds {
            completed,
            collided,
            timed_out,
        }
    }

    /// Take the completion of the queue read `completed` and acknowledge it.
    pub fn take_mac_tx_completion(
        &mut self,
        completed: MacTxCompleted,
    ) -> MacTxCompletionObservation {
        let MacTxCompleted { queue } = completed;

        let bank = queue.bank();
        let tx_results = &self.block_ack;
        let (trigger_based_packet_count, last_tx_was_trigger_based) = match queue {
            MacTxQueueIndex::Zero => {
                let information = tx_results.read_tx_queue_information_q0();
                (
                    information.trigger_based_packet_count().to_u8(),
                    information.last_tx_was_trigger_based(),
                )
            }
            MacTxQueueIndex::One => {
                let information = tx_results.read_tx_queue_information_q1();
                (
                    information.trigger_based_packet_count().to_u8(),
                    information.last_tx_was_trigger_based(),
                )
            }
            MacTxQueueIndex::Two => {
                let information = tx_results.read_tx_queue_information_q2();
                (
                    information.trigger_based_packet_count().to_u8(),
                    information.last_tx_was_trigger_based(),
                )
            }
            MacTxQueueIndex::Three => {
                let information = tx_results.read_tx_queue_information_q3();
                (
                    information.trigger_based_packet_count().to_u8(),
                    information.last_tx_was_trigger_based(),
                )
            }
        };
        let completion = &self.tx_completion;
        let secondary_trigger_based_packet_count = (completion
            .read_aux_c(bank)
            .secondary_trigger_based_packet_count())
        .to_u8();
        let primary = completion.read_primary(bank);
        let alternate = completion.read_alternate(bank);
        let last_transmission = if last_tx_was_trigger_based {
            MacTxFlow::TriggerBased
        } else {
            MacTxFlow::Ordinary
        };
        let (status, detail) = if matches!(last_transmission, MacTxFlow::TriggerBased) {
            (alternate.status(), U32::from(alternate.detail()))
        } else {
            (primary.status(), U32::from(primary.detail()))
        };
        let status = MacTxCompletionStatus::observed(status, detail);
        let common = &mut self.tx_common;
        let flow = if queue::queue_in_trigger_flow(common, queue) {
            MacTxFlow::TriggerBased
        } else {
            MacTxFlow::Ordinary
        };
        queue::acknowledge_completion(common, queue);
        common.order(Fence::All);
        MacTxCompletionObservation {
            status,
            flow,
            trigger_based_packet_count,
            last_transmission,
            secondary_trigger_based_packet_count,
            ack_snr: MacAckSnr(primary.ack_snr_encoded()),
        }
    }

    /// Take the completion of an A-MPDU or a BlockAckReq with the BlockAck that
    /// its queue captured.
    ///
    /// The BlockAck is read before the completion is acknowledged. That order is
    /// ours: the vendor acknowledges first
    /// (`libpp[lmac.o]::lmacProcessTxComplete`, `hal_mac_clr_txq_state` at +0x14a)
    /// and reads the BlockAck behind its dispatch at +0x180. Neither order is known
    /// to be needed: the queue is not started again before both are done.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_mac_tx.o]::hal_mac_tx_get_blockack`.
    pub fn take_mac_block_ack_completion(
        &mut self,
        completed: MacTxCompleted,
    ) -> MacTxBlockAckCompletion {
        let block_ack = self.captured_block_ack(completed.queue);
        let tx = self.take_mac_tx_completion(completed);
        MacTxBlockAckCompletion { tx, block_ack }
    }

    /// Take the queue read `collided` off the air's contention: disabled, then its collision
    /// acknowledged. Its chain is not on the air, and is the software's again.
    ///
    /// While the bit stands the queue sends nothing and its timeout does not rise, 520 of 520, so
    /// nothing is held off and nothing waited for before the disable. The bit cleared alone sends
    /// the chain with the window that it had, 520 of 520: the disable goes first.
    ///
    /// SOURCE(esp32s31): `HW_WIFIMAC_TX_TIE_OF_TWO_QUEUES_20261225`,
    /// `HW_WIFIMAC_TX_COLLISION_CAUSE_IS_AN_EVENT_20261226`; the pinned `libpp.a`,
    /// `lmacProcessCollisions_task`: `hal_mac_txq_disable` (+0x44), then `hal_mac_clr_txq_state`
    /// of the collisions (+0x74).
    pub fn take_collided_mac_tx<M: DmaWindow>(&mut self, collided: MacTxCollided)
    where
        P: Reaches<M>,
    {
        let MacTxCollided { queue } = collided;
        queue::disable_queue::<M, P>(&mut self.tx_queue_control, queue);
        self.tx_queue_control.order(Fence::All);
        queue::acknowledge_collision(&mut self.tx_common, queue);
        self.tx_common.order(Fence::All);
    }

    /// Abort the queue read `timed_out` by the vendor's sequence, in one step: force CCA to
    /// three, settle [`MAC_TX_ABORT_SETTLE`], sample VALID and clear it,
    /// release CCA, disable the queue if it was still valid, then
    /// acknowledge its timeout edge.
    ///
    /// Nothing is read back to decide: a queue that was valid is disabled and
    /// its chain returns through `aborted`; one that was not is on the air.
    ///
    /// SOURCE(esp32s31): complete `libpp[lmac.o]::lmacStopTransmit`
    /// (`PROMOTED_LMAC_TX`): CCA forced, the 16 us delay, VALID sampled and
    /// cleared, CCA released, the queue disabled only if it was valid.
    pub fn abort_mac_tx<
        'registers,
        M: DmaWindow,
        K: oer_portable_time_contracts_settle::SettleCounter + ?Sized,
        R,
    >(
        &'registers mut self,
        timed_out: MacTxTimedOut,
        counter: &K,
        aborted: impl FnOnce(MacTxQueueAborted<'registers>) -> R,
    ) -> MacTxAbortOutcome<R>
    where
        P: Reaches<M>,
    {
        let MacTxTimedOut { queue } = timed_out;
        self.stop_waiting(queue, counter, aborted)
    }

    /// Take `queue` back though its timeout's edge has not risen: the sequence of
    /// [`Self::abort_mac_tx`]. The caller's own state is the proof that the queue holds a chain. One
    /// that the MAC already took, its VALID clear, is on the air, and nothing is written for it.
    pub fn take_back_mac_tx<
        M: DmaWindow,
        K: oer_portable_time_contracts_settle::SettleCounter + ?Sized,
    >(
        &mut self,
        queue: MacTxQueueIndex,
        counter: &K,
    ) -> MacTxAbortOutcome<()>
    where
        P: Reaches<M>,
    {
        if !queue::queue_valid(&self.tx_queue_control, queue) {
            return MacTxAbortOutcome::OnAir;
        }
        self.stop_waiting(queue, counter, |_aborted| ())
    }

    /// [`Self::abort_mac_tx`] of `queue`.
    fn stop_waiting<
        'registers,
        M: DmaWindow,
        K: oer_portable_time_contracts_settle::SettleCounter + ?Sized,
        R,
    >(
        &'registers mut self,
        queue: MacTxQueueIndex,
        counter: &K,
        aborted: impl FnOnce(MacTxQueueAborted<'registers>) -> R,
    ) -> MacTxAbortOutcome<R>
    where
        P: Reaches<M>,
    {
        let common = &mut self.tx_common;
        let queue_control = &mut self.tx_queue_control;
        queue::set_cca_force(common, U32::constant::<3>());
        common.order(Fence::All);
        // The vendor's fixed delay.
        oer_portable_time_contracts_settle::hold(oer_portable_time_contracts_settle::Settle::new(
            MAC_TX_ABORT_SETTLE,
            counter,
        ));
        let was_valid = queue::queue_valid(queue_control, queue);
        queue::invalidate_queue::<M, P>(queue_control, queue);
        queue::set_cca_force(common, U32::constant::<0>());
        if was_valid {
            queue::disable_queue::<M, P>(queue_control, queue);
        }
        // Sampled after the disable: an edge or a collision rising until then would
        // otherwise stay for the queue's next publication.
        let [collided, timed_out] = queue::not_sent(common);
        if timed_out.includes(queue.set()) {
            queue::acknowledge_timeout(common, queue);
        }
        if was_valid && collided.includes(queue.set()) {
            // The bit cleared before the disable would send the chain.
            common.order(Fence::All);
            queue::acknowledge_collision(common, queue);
        }
        common.order(Fence::All);
        if was_valid {
            MacTxAbortOutcome::Aborted(aborted(MacTxQueueAborted::new()))
        } else {
            MacTxAbortOutcome::OnAir
        }
    }

    /// The PPDU's words of an idle `queue`: the chain's head and format, the
    /// vector, the length, the powers and the priorities. The queue does not
    /// start: its timeout, EDCA, protection and ENABLE|VALID are
    /// [`Self::start_chain_mac_tx`]'s.
    ///
    /// SOURCE(esp32s31): `libpp[hal_mac_tx.o]::hal_mac_tx_set_ppdu`, but for three things. The BSS
    /// color is the program's: the vendor reads it back from the word it was written to.
    /// Nothing is armed for a Trigger, which the vendor does for an HE PPDU without software's
    /// HE Control (`BLOB_LIBPP_MAC_TX_SET_TB`). An RTS is asked for by
    /// [`Self::start_chain_mac_tx`], where the vendor asks here
    /// (`BLOB_LIBPP_TX_PROTECTION_ARGUMENTS`).
    pub fn program_ppdu<M: DmaWindow>(
        &mut self,
        queue: MacTxQueueIndex,
        head: DmaRef<WifiTxDmaDescriptor<M>>,
        program: MacTxProgram,
    ) where
        P: Reaches<M>,
    {
        match program {
            MacTxProgram::Legacy(program) => self.program_legacy_mac_tx_ppdu(queue, head, program),
            MacTxProgram::Ht(program) => self.program_ht_mac_tx_ppdu(queue, head, program),
            MacTxProgram::He(program) => self.program_he_mac_tx_ppdu(queue, head, program),
        }
    }

    /// Program `queue` for the chain at `head` and start it: the timeout,
    /// the PPDU's vector words, EDCA and protection, then ENABLE|VALID, each
    /// side fenced. Nothing is read: the caller's own state is the proof the
    /// queue holds no chain.
    ///
    /// SOURCE(esp32s31): the recovered `libpp[lmac.o]::lmacSetTxFrame` parent's order
    /// (`hal_mac_tx_config_timeout`, `hal_mac_tx_set_ppdu`, the EDCA and
    /// protection writes), then the publication prefix of
    /// `libpp[hal_mac_tx.o]::hal_mac_txq_enable`.
    pub fn start_chain_mac_tx<M: DmaWindow>(
        &mut self,
        queue: MacTxQueueIndex,
        head: DmaRef<WifiTxDmaDescriptor<M>>,
        program: MacTxProgram,
    ) where
        P: Reaches<M>,
    {
        let settings = program.queue();
        self.write_mac_tx_timeout(queue, settings.timeout.field());
        self.program_ppdu(queue, head, program);
        queue::configure_edca(
            &mut self.tx_queue_control,
            queue,
            settings.aifsn.field(),
            settings.backoff.field(),
            settings.interface,
        );
        queue::configure_protection(
            &mut self.tx_queue_control,
            queue,
            program.control().protection,
        );
        self.tx_queue_control.order(Fence::All);
        queue::publish_queue::<M, P>(&mut self.tx_queue_control, queue);
        self.tx_queue_control.order(Fence::All);
    }

    /// MEASURE: ENABLE and VALID of `queue`, read once; nothing is written.
    pub fn stands_mac_tx(&self, queue: MacTxQueueIndex) -> (bool, bool) {
        let control = self.tx_queue_control.read_control_n(queue.bank());
        (control.enable(), control.valid())
    }

    /// Detach `queue` after its completion was taken: disable it, then read
    /// that ENABLE and VALID are clear.
    ///
    /// The vendor has no such step: `libpp[lmac.o]::lmacProcessTxopQComplete` makes
    /// no write of the queue's CONTROL after a completion. Ours makes the release of
    /// the chain's memory an observed fact (`HW_WIFIMAC_TX_DETACH_RELEASES_20261218`).
    ///
    /// # Errors
    ///
    /// [`MacTxDetachStuck`]: a bit still set after the disable, which the
    /// hardware must not do; the queue keeps its chain.
    pub fn detach_completed_mac_tx<M: DmaWindow>(
        &mut self,
        queue: MacTxQueueIndex,
    ) -> Result<(), MacTxDetachStuck>
    where
        P: Reaches<M>,
    {
        let queue_control = &mut self.tx_queue_control;
        queue::disable_queue::<M, P>(queue_control, queue);
        queue_control.order(Fence::All);
        if queue::queue_enabled(queue_control, queue) || queue::queue_valid(queue_control, queue) {
            return Err(MacTxDetachStuck);
        }
        Ok(())
    }
}

/// The program of one chain's PPDU, by its format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacTxProgram {
    Legacy(MacLegacyTxProgram),
    Ht(MacHtTxProgram),
    He(MacHeTxProgram),
}

impl MacTxProgram {
    /// The control frame's part.
    const fn control(&self) -> &MacTxControlFrame {
        match self {
            Self::Legacy(program) => &program.parameters.control,
            Self::Ht(program) => &program.parameters.control,
            Self::He(program) => &program.parameters.control,
        }
    }

    /// The queue's part.
    const fn queue(&self) -> &MacTxQueueSettings {
        match self {
            Self::Legacy(program) => &program.parameters.queue,
            Self::Ht(program) => &program.parameters.queue,
            Self::He(program) => &program.parameters.queue,
        }
    }
}

/// A queue whose ENABLE or VALID still read set after its disable: what the
/// hardware must not do. The queue keeps its chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacTxDetachStuck;

/// The fields of one PLCP1%s publication.
#[derive(Clone, Copy)]
struct Plcp1 {
    legacy_signal: U32<{ plcp1::LEGACY_SIGNAL_WIDTH }>,
    rate: PlcpRate,
    key_entry_index: U32<{ plcp1::KEY_ENTRY_INDEX_WIDTH }>,
    interface: Interface,
    vector_format: VectorFormat,
    channel_width: HtChannelWidth,
}

#[cfg(test)]
mod start_tests;
#[cfg(test)]
mod tests;
