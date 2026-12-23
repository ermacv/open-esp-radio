//! Opaque rate-schedule records and the hardware inputs the family's
//! association rate control selects.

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

impl RateScheduleRef {
    /// Bind an immutable record from the family rate policy to its format family.
    pub const fn from_record(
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
    /// The record index carried in its source format.
    pub const fn index(self) -> u8 {
        let [_, _, _, _, _, _, _, _, _, _, index, _] = self.record;
        *index
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Decoded record values supplied by the family rate policy.
pub struct RateScheduleRecordState {
    /// Initial rate code in the family's domain.
    pub rate: u8,
    /// Publication budget carried by the record.
    pub retry_limit: u8,
    /// Record index used by adaptive rate control.
    pub index: u8,
    /// Selector used by the family's adaptive rate control.
    pub adaptive: u8,
}

/// Hardware inputs selected by the family's association rate-control policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BeamformingReportRate {
    mode: u8,
    rate: u16,
    coding: ReportCoding,
}

/// How a beamforming report goes: the recovered policy sets DCM, ER SU and
/// the matching ER SU ACK together, or none of them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReportCoding {
    Plain,
    DcmExtendedRange,
}

impl BeamformingReportRate {
    /// Construct the complete report-rate and matching ACK request.
    pub const fn new(mode: u8, rate: u16, coding: ReportCoding) -> Self {
        Self { mode, rate, coding }
    }

    /// PHY signal mode.
    pub const fn signal_mode(self) -> u8 {
        self.mode
    }

    /// Hardware rate code.
    pub const fn rate_code(self) -> u16 {
        self.rate
    }

    /// DCM selector.
    pub const fn dcm(self) -> bool {
        matches!(self.coding, ReportCoding::DcmExtendedRange)
    }

    /// ER SU selector.
    pub const fn extended_range_single_user(self) -> bool {
        matches!(self.coding, ReportCoding::DcmExtendedRange)
    }

    /// Matching ER SU ACK selector.
    pub const fn extended_range_ack(self) -> bool {
        matches!(self.coding, ReportCoding::DcmExtendedRange)
    }
}
