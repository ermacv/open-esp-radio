//! Protection inputs and decisions shared by upper-MAC and the family policy.
use oer_portable_values_bounded::Set;
use oer_protocols_ieee80211_contracts_lower_mac::TxResponse;
use oer_protocols_ieee80211_wire::{
    ampdu::PsduOctets,
    he::{HeTxopDurationRtsThreshold, TxopRtsSaid},
    phy::{LegacyRate, PhyRate},
    protection::{ErpProtection, HtProtectionMode},
    rates::{RateSelection, SupportedRate, of_rate_elements},
};

/// Non-HT rates in one BSSBasicRateSet.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BasicRates(Set<SupportedRate>);

impl BasicRates {
    /// No rate.
    pub const EMPTY: Self = Self(Set::EMPTY);

    /// Rates that every ERP station supports when a BSS names no usable
    /// rate: 1, 2, 5.5, 11, 6, 12 and 24 Mb/s.
    pub const ERP_MANDATORY: Self = Self(
        SupportedRate::Dsss1M
            .set()
            .union(SupportedRate::Dsss2M.set())
            .union(SupportedRate::Cck5M5.set())
            .union(SupportedRate::Cck11M.set())
            .union(SupportedRate::Ofdm6M.set())
            .union(SupportedRate::Ofdm12M.set())
            .union(SupportedRate::Ofdm24M.set()),
    );

    /// Lowest mandatory ERP control rate.
    pub const ERP_MANDATORY_HEAD: LegacyRate = SupportedRate::Dsss1M.rate();
}

// The mandatory set's first entry is present and eligible both with and
// without ERP protection, so its iterator has this head before skip(1).
const _: () = {
    if !(BasicRates::ERP_MANDATORY
        .0
        .includes(SupportedRate::Dsss1M.set())
        && matches!(BasicRates::ERP_MANDATORY_HEAD, LegacyRate::Dsss1M))
    {
        panic!("the mandatory ERP set begins with its head, 1 Mb/s");
    }
};

impl BasicRates {
    /// Collect rates marked basic in Supported Rates and Extended Supported
    /// Rates element bodies.
    pub fn from_rate_elements(supported: &[u8], extended: &[u8]) -> Self {
        Self(of_rate_elements(supported, extended, RateSelection::Basic))
    }

    /// Whether no requirement or rate is present.
    pub const fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    /// The rates of the set, each with its long preamble.
    pub fn rates(self) -> impl Iterator<Item = LegacyRate> {
        self.0.members().map(SupportedRate::rate)
    }
}

/// The network's threshold of time by which an RTS goes: dot11TXOPDurationRTSThreshold.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TxopRtsThreshold {
    /// The rule is off, as it is until a network's element switches it on.
    #[default]
    Off,
    /// A TXOP as long as this, or longer, begins with an RTS.
    At(HeTxopDurationRtsThreshold),
}

impl TxopRtsThreshold {
    /// What it is once the access point `said` this (IEEE Std 802.11-2024, 26.2.1).
    #[must_use]
    pub const fn after(self, said: TxopRtsSaid) -> Self {
        match said {
            TxopRtsSaid::Unchanged => self,
            TxopRtsSaid::Off => Self::Off,
            TxopRtsSaid::At(threshold) => Self::At(threshold),
        }
    }
}

/// Protection facts advertised by the BSS that one PPDU belongs to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BssProtection {
    /// ERP protection requirements advertised by the BSS.
    pub erp: ErpProtection,
    /// HT protection mode advertised by the BSS.
    pub ht: HtProtectionMode,
    /// HE Operation TXOP Duration RTS Threshold of the BSS.
    pub he_txop_rts_threshold: TxopRtsThreshold,
    /// Advertised BSS basic rate set.
    pub basic_rates: BasicRates,
    /// Capability Information Short Preamble.
    pub short_preamble: bool,
}

impl BssProtection {
    /// A BSS without protection requirements whose basic rates are unknown.
    pub const UNPROTECTED: Self = Self {
        erp: ErpProtection::NONE,
        ht: HtProtectionMode::None,
        he_txop_rts_threshold: TxopRtsThreshold::Off,
        basic_rates: BasicRates::EMPTY,
        short_preamble: false,
    };
}

/// Local dot11RTSThreshold in PSDU bytes.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct RtsLengthThreshold(u16);

impl RtsLengthThreshold {
    /// Construct the local dot11RTSThreshold in PSDU octets.
    pub const fn new(bytes: u16) -> Self {
        Self(bytes)
    }

    /// Threshold in PSDU octets.
    pub const fn bytes(self) -> u16 {
        self.0
    }

    /// Whether `psdu` is longer.
    pub(super) const fn exceeded_by(self, psdu: PsduOctets) -> bool {
        psdu.get() > self.0 as u32
    }
}

/// Who a PPDU is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxReceiver {
    /// Unicast receiver.
    Individual,
    /// Multicast or broadcast receiver.
    Group,
}

impl TxReceiver {
    /// Who a PPDU that solicits `response` is for: a group answers neither a frame nor an RTS
    /// (IEEE Std 802.11-2024, 10.3.6).
    pub const fn of(response: TxResponse) -> Self {
        match response {
            TxResponse::None => Self::Group,
            TxResponse::Ack | TxResponse::BlockAck => Self::Individual,
        }
    }
}

/// The PSDU carried by one PPDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxPsdu {
    /// One MPDU, of the PSDU's length with its MIC and FCS.
    Mpdu(PsduOctets),
    /// One A-MPDU.
    Ampdu,
}

/// One PPDU presented for protection selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProtectedPpdu {
    /// PHY rate of the PPDU.
    pub rate: PhyRate,
    /// Who it is for.
    pub receiver: TxReceiver,
    /// Payload form.
    pub psdu: TxPsdu,
}
