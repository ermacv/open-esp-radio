//! Rust-owned ESP32-S31 PHY D-code calibration.
//!
//! The required root is ROM `phy_dcode_cal_init` at `0x2f82_b8da`, size
//! 128 bytes. It visits Wi-Fi channels 1, 5, 10 and 14 through the
//! frequency-table switch path, resets four CKGEN fields through PHY-I2C,
//! reads two six-bit D-code values a channel, and stores the resulting eight
//! bytes through the global `phy_param` pointer.
//!
//! [`dcode`] is that root, whole: a plain function lent the registers and the
//! record, over [`crate::analog::rfpll::set_table_frequency`] and
//! [`reset_ckgen`]. The four-byte ROM table and eight output bytes are
//! Rust-owned values; no ROM RAM or callback table is required. The parent
//! publishes the eight codes into the state.

mod procedure;
pub use procedure::dcode;
pub(crate) use procedure::reset_ckgen;

/// Two D-codes read from the RFPLL, six bits each. A pair that was not read is no pair: the
/// absence is its holder's `Option`, and a code read as zero is a reading.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DcodePair {
    first: u8,
    second: u8,
}

impl DcodePair {
    /// The two fields as read.
    pub(crate) const fn read(first: u8, second: u8) -> Self {
        Self { first, second }
    }

    /// The two codes.
    pub const fn codes(self) -> [u8; 2] {
        [self.first, self.second]
    }

    /// The pair as external codes, none when either is zero.
    ///
    /// SOURCE(esp32s31): libphy `phy_txiq_cal_init` and `phy_set_rx_gain_cal_iq_new` write
    /// channel six's two codes only where neither is zero.
    pub(crate) const fn external(self) -> Option<ExternalDcodes> {
        if self.first == 0 || self.second == 0 {
            None
        } else {
            Some(ExternalDcodes(self))
        }
    }
}

/// A pair the RFPLL takes as its external codes: neither is zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ExternalDcodes(DcodePair);

impl ExternalDcodes {
    /// The two codes.
    pub(crate) const fn codes(self) -> [u8; 2] {
        self.0.codes()
    }
}

/// The D-codes of the four channels [`dcode`] visits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChannelDcodes {
    pub channel_1: DcodePair,
    /// The pair the IQ calibrations write at channel six.
    pub channel_5: DcodePair,
    pub channel_10: DcodePair,
    pub channel_14: DcodePair,
}

impl ChannelDcodes {
    /// The eight codes in the channels' order, as the vendor's parameters hold them.
    pub const fn codes(self) -> [u8; 8] {
        let [a, b] = self.channel_1.codes();
        let [c, d] = self.channel_5.codes();
        let [e, f] = self.channel_10.codes();
        let [g, h] = self.channel_14.codes();
        [a, b, c, d, e, f, g, h]
    }

    /// Codes for a test.
    #[cfg(test)]
    pub(crate) const fn of([a, b, c, d, e, f, g, h]: [u8; 8]) -> Self {
        Self {
            channel_1: DcodePair::read(a, b),
            channel_5: DcodePair::read(c, d),
            channel_10: DcodePair::read(e, f),
            channel_14: DcodePair::read(g, h),
        }
    }
}

/// The D-codes' place: nothing was read, or what was.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dcodes {
    Unread,
    Read(ChannelDcodes),
}

impl Dcodes {
    /// The eight codes as the vendor's parameters hold them: zeros until they are read.
    pub const fn codes(self) -> [u8; 8] {
        match self {
            Self::Unread => [0; 8],
            Self::Read(codes) => codes.codes(),
        }
    }
}

#[cfg(test)]
mod journal_tests;
