//! Opaque rate-schedule records, the codes and places in them, and the
//! report profile the family's association rate control selects.

use crate::rate_control::SuccessShare;
use oer_portable_values_bounded::{Index, bits::U32};

/// Octets in an opaque rate record supplied by the family policy.
pub const RATE_SCHEDULE_RECORD_SIZE: usize = 12;

/// The format family of a rate-schedule record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum RateScheduleKind {
    // Deliberately sparse internal tags keep LLVM from materializing a
    // nine-pointer jump table in internal SRAM.  These values never cross the
    // source-owned schedule identity.
    /// OFDM control exchange record.
    BarOfdm = 0x03,
    /// Basic OFDM record.
    BasicOfdm = 0x19,
    /// HE record.
    Dot11Ax = 0x2f,
    /// DSSS/CCK record.
    Dot11B = 0x44,
    /// Non-HT OFDM record.
    Dot11G = 0x62,
    /// HT record.
    Dot11N = 0x83,
    /// Espressif LR record.
    Lora = 0xa1,
    /// Dedicated P2P OFDM record.
    P2pDot11G = 0xc8,
    /// Dedicated P2P HT record.
    P2pDot11N = 0xf1,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Immutable record identity supplied by the family rate policy; contains no retry state.
pub struct RateScheduleRef {
    kind: RateScheduleKind,
    record: &'static [u8; RATE_SCHEDULE_RECORD_SIZE],
}

/// A record's place in its arena, the fastest at zero: the largest arena has
/// sixteen.
pub type RecordIndex = Index<16>;

/// A rate as the vendor's schedules name it (`wifi_phy_rate_t`). Its MCS codes
/// mean another rate in another kind of schedule ([`crate::rate_code`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct RateCode(u8);

impl RateCode {
    /// The code a record's octet holds.
    pub const fn new(code: u8) -> Self {
        Self(code)
    }

    /// Its octet.
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl RateScheduleRef {
    /// Bind an immutable record of an arena to its format family.
    pub(crate) const fn from_record(
        kind: RateScheduleKind,
        record: &'static [u8; RATE_SCHEDULE_RECORD_SIZE],
    ) -> Self {
        Self { kind, record }
    }
    /// The exact immutable record supplied by the family policy.
    pub const fn record(self) -> &'static [u8; RATE_SCHEDULE_RECORD_SIZE] {
        self.record
    }
    /// The format family of the supplied record.
    pub const fn kind(self) -> RateScheduleKind {
        self.kind
    }
    /// The record's place, which its arena wrote into it: none is past 15.
    pub const fn index(self) -> RecordIndex {
        let [_, _, _, _, _, _, _, _, _, _, index, _] = self.record;
        RecordIndex::of_number(U32::<4>::field::<0>(*index as u32))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Decoded record values supplied by the family rate policy.
pub struct RateScheduleRecordState {
    /// Initial rate code in the family's domain.
    pub rate: RateCode,
    /// Publication budget carried by the record.
    pub retry_limit: u8,
    /// The share of its transmissions at which it is worth its place, zero for a
    /// record without one (octet 9).
    pub threshold: SuccessShare,
    /// The record's place in its arena.
    pub index: RecordIndex,
}

/// The profile a station's beamforming reports go at: the three that the
/// recovered policy chooses among. Each says the signal mode, the rate, and
/// DCM, ER SU and the matching ER SU acknowledgement together.
///
/// SOURCE(esp32s31): complete `libpp[trc.o]::trc_set_bf_report_rate`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BeamformingReportRate {
    /// A good link: mode one, code 16, the lowest index.
    LowestIndex,
    /// A bad link to a peer that takes both: mode two, code 16, with DCM in the
    /// extended-range format.
    DcmExtendedRange,
    /// A bad link otherwise: mode zero, code 11, OFDM at 6 Mb/s.
    Ofdm6M,
}
