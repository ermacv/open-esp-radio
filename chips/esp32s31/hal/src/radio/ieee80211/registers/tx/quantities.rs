//! The quantities of a queue program, each as its field's type: checked
//! once where it is made, so a program is whole and its writers take its
//! values as they are.
//!
//! A constructor that takes a bounded value of another width checks at
//! compile time, where it is monomorphized, that the field holds every
//! value of it.

use core::num::NonZeroU16;

use oer_chips_esp32s31_pac::wifi_mac::{
    config, data_length, he_su_signal_a1, ht_descriptor_counts, plcp1, protection,
};
use oer_portable_bounded::Length;
use oer_portable_bounded::bits::{U8, U16, U32};

use crate::radio::ieee80211::dma::transmit::TxPsdu;
use crate::radio::ieee80211::registers::MacKeyEntryIndex;

/// The time a queue's chain may wait to go, in TU (1 024 µs): the queue
/// configuration's `TIMEOUT` field, `CONFIG[11:0]`.
///
/// SOURCE: `libpp[hal_mac_tx.o]::hal_mac_tx_config_timeout` (pinned
/// `libpp.a` `4b9cd74b…`) writes it from `lmacSetTxFrame`'s remaining MSDU
/// lifetime, in TU. When the time has passed the MAC raises
/// `STATUS.TX_TIMEOUT` and `QUEUE_STATE.TIMEOUT_QUEUE_n`, and the vendor's
/// `lmacProcessTxTimeout` disables the queue. When the hardware begins
/// counting (the start, or the first attempt) is not known.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MacTxTimeout(U32<{ config::TIMEOUT_WIDTH }>);

impl MacTxTimeout {
    /// `units` TU, a value of `WIDTH` bits, which the field holds whole.
    pub const fn time_units<const WIDTH: u32>(units: U16<WIDTH>) -> Self {
        const {
            if WIDTH > config::TIMEOUT_WIDTH {
                panic!("the timeout field holds every value of the time");
            }
        };
        Self(U32::field::<0>(word_of_u16(units.get())))
    }

    /// The time in TU.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    pub(super) const fn field(self) -> U32<{ config::TIMEOUT_WIDTH }> {
        self.0
    }
}

/// The arbitration interframe space number a queue waits before it counts
/// its backoff: `CONFIG[27:24]`.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MacAifsn(U32<{ config::AIFSN_WIDTH }>);

impl MacAifsn {
    /// `slots`, a value of `WIDTH` bits, which the field holds whole.
    pub const fn slots<const WIDTH: u32>(slots: U8<WIDTH>) -> Self {
        const {
            if WIDTH > config::AIFSN_WIDTH {
                panic!("the AIFSN field holds every value");
            }
        };
        Self(U32::field::<0>(u32::from_le_bytes([slots.get(), 0, 0, 0])))
    }

    /// The number of slots.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    pub(super) const fn field(self) -> U32<{ config::AIFSN_WIDTH }> {
        self.0
    }
}

/// The backoff in slots a queue counts down: `CONFIG[21:12]`.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MacBackoff(U32<{ config::CONTENTION_WINDOW_WIDTH }>);

impl MacBackoff {
    /// The width of the field.
    pub const WIDTH: u32 = config::CONTENTION_WINDOW_WIDTH;

    /// `slots`, a value of `WIDTH` bits, which the field holds whole.
    pub const fn slots<const WIDTH: u32>(slots: U16<WIDTH>) -> Self {
        const {
            if WIDTH > config::CONTENTION_WINDOW_WIDTH {
                panic!("the backoff field holds every value");
            }
        };
        Self(U32::field::<0>(word_of_u16(slots.get())))
    }

    /// The number of slots.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    pub(super) const fn field(self) -> U32<{ config::CONTENTION_WINDOW_WIDTH }> {
        self.0
    }
}

/// A power code of a PPDU, the byte of the queue's `POWER%s` fields: an
/// index of the PHY's transmit gain table, not a power in dBm.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MacTxPowerCode(u8);

impl MacTxPowerCode {
    /// The code `code` of the PHY's table.
    pub const fn new(code: u8) -> Self {
        Self(code)
    }

    /// The code of a calibrated gain-table index, as the vendor stores the
    /// signed byte: its two's complement bits.
    pub const fn of_index(index: i8) -> Self {
        Self(u8::from_le_bytes(index.to_le_bytes()))
    }

    /// The code as the power fields hold it.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// The LENGTH of a legacy PPDU's L-SIG: the PSDU's octets, its FCS
/// included (IEEE Std 802.11-2020, 17.3.4.4), `PLCP1`'s legacy signal.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MacLegacyLength(U32<{ plcp1::LEGACY_SIGNAL_WIDTH }>);

impl MacLegacyLength {
    /// The PSDU a lay of the installation made: every PSDU of a buffer of
    /// `BYTES` octets fits the field.
    pub const fn of_psdu<const BYTES: usize>(psdu: TxPsdu<BYTES>) -> Self {
        const {
            if TxPsdu::<BYTES>::MAX > plcp1::LEGACY_SIGNAL_MAX as usize {
                panic!("the legacy signal holds every PSDU of the buffer");
            }
        };
        // At most `TxPsdu::MAX`, which fits the field.
        Self(U32::field::<0>(word_of_usize(psdu.octets())))
    }

    /// The octets.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    pub(super) const fn field(self) -> U32<{ plcp1::LEGACY_SIGNAL_WIDTH }> {
        self.0
    }
}

/// The LENGTH of an HT-SIG: the PSDU's octets, an A-MPDU's whole
/// (IEEE Std 802.11-2020, 19.3.9.4.3), never zero.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MacHtLength(NonZeroU16);

impl MacHtLength {
    /// `octets` octets.
    pub const fn octets(octets: NonZeroU16) -> Self {
        Self(octets)
    }

    /// The PSDU a lay of the installation made: every PSDU of a buffer of
    /// `BYTES` octets fits HT-SIG's LENGTH.
    pub const fn of_psdu<const BYTES: usize>(psdu: TxPsdu<BYTES>) -> Self {
        const {
            if TxPsdu::<BYTES>::MAX > u16::MAX as usize {
                panic!("HT-SIG's LENGTH holds every PSDU of the buffer");
            }
        };
        let [low, high, ..] = psdu.octets().to_le_bytes();
        // A PSDU holds its FCS: four octets at least, so one more than
        // its octets less one is its octets.
        Self(NonZeroU16::MIN.saturating_add(u16::from_le_bytes([low, high]).saturating_sub(1)))
    }

    /// The octets of an A-MPDU, delimiters and padding included. Its sender
    /// bounds it by the recipient's Maximum A-MPDU Length, whose longest is
    /// the field's; a longer one, which it never makes, reads as the
    /// longest.
    pub const fn of_ampdu(octets: u32) -> Self {
        const LONGEST: u32 = u16::MAX as u32;
        let [low, high, ..] = if octets < LONGEST { octets } else { LONGEST }.to_le_bytes();
        // An A-MPDU holds a delimiter, so it is not empty: one more than its
        // octets less one is its octets.
        Self(NonZeroU16::MIN.saturating_add(u16::from_le_bytes([low, high]).saturating_sub(1)))
    }

    /// The octets as HT-SIG's LENGTH holds them.
    pub const fn get(self) -> u16 {
        self.0.get()
    }

    /// The octets as `DATA_LENGTH.HT40_LENGTH` holds them, which is wider.
    pub(super) const fn ht40_field(self) -> U32<{ data_length::HT40_LENGTH_WIDTH }> {
        const {
            if data_length::HT40_LENGTH_WIDTH < u16::BITS {
                panic!("the HT40 length holds every HT-SIG length");
            }
        };
        U32::field::<0>(word_of_u16(self.0.get()))
    }
}

/// The APEP_LENGTH of an HE SU PPDU: the octets of its A-MPDU before its
/// padding (IEEE Std 802.11-2020, 27.3.11.7), never zero.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MacHeApepLength(NonZeroU16);

impl MacHeApepLength {
    /// `octets` octets.
    pub const fn octets(octets: NonZeroU16) -> Self {
        Self(octets)
    }

    /// The PSDU a lay of the installation made: every PSDU of a buffer of
    /// `BYTES` octets fits HT-SIG's LENGTH.
    pub const fn of_psdu<const BYTES: usize>(psdu: TxPsdu<BYTES>) -> Self {
        const {
            if TxPsdu::<BYTES>::MAX > u16::MAX as usize {
                panic!("HT-SIG's LENGTH holds every PSDU of the buffer");
            }
        };
        let [low, high, ..] = psdu.octets().to_le_bytes();
        // A PSDU holds its FCS: four octets at least, so one more than
        // its octets less one is its octets.
        Self(NonZeroU16::MIN.saturating_add(u16::from_le_bytes([low, high]).saturating_sub(1)))
    }

    /// The octets.
    pub const fn get(self) -> u16 {
        self.0.get()
    }
}

/// The number of descriptors of an HT A-MPDU, one an MPDU: the queue's
/// `DESCRIPTOR_COUNT_A` field.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MacTxDescriptorCount(U32<{ ht_descriptor_counts::DESCRIPTOR_COUNT_A_WIDTH }>);

impl MacTxDescriptorCount {
    /// One descriptor: a single MPDU.
    pub const ONE: Self = Self(U32::constant::<1>());

    /// The count of an aggregate of a head and `rest` MPDUs more, of at
    /// most `MAX`, which the field holds whole with the head.
    pub const fn of_head_and<const MAX: usize>(rest: Length<MAX>) -> Self {
        const {
            if MAX >= ht_descriptor_counts::DESCRIPTOR_COUNT_A_MAX as usize {
                panic!("the descriptor count holds every aggregate's count");
            }
        };
        Self(U32::field::<0>(word_of_usize(rest.get().saturating_add(1))))
    }

    /// The count.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    pub(super) const fn field(self) -> U32<{ ht_descriptor_counts::DESCRIPTOR_COUNT_A_WIDTH }> {
        self.0
    }
}

/// The number of descriptors of an HE SU A-MPDU, at most 32: the
/// aggregate the HE queue program is qualified for.
///
/// SOURCE: `chips/esp32s31/registers/evidence/hil-open.toml`, the HE20
/// runs of 2026-07-29 (32-MPDU aggregates, full BlockAck bitmap
/// `0x00000000ffffffff`). A larger HE aggregate was not run.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MacHeDescriptorCount(MacTxDescriptorCount);

impl MacHeDescriptorCount {
    /// The most MPDUs of a qualified HE aggregate.
    pub const MAX: usize = 32;

    /// One descriptor: a single MPDU.
    pub const ONE: Self = Self(MacTxDescriptorCount::ONE);

    /// The count of an aggregate of a head and `rest` MPDUs more, of at
    /// most `MAX`, which leaves the aggregate within [`Self::MAX`].
    pub const fn of_head_and<const MAX: usize>(rest: Length<MAX>) -> Self {
        const {
            if MAX >= Self::MAX {
                panic!("an HE aggregate holds at most 32 MPDUs");
            }
        };
        Self(MacTxDescriptorCount::of_head_and(rest))
    }

    /// The count.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    pub(super) const fn field(self) -> U32<{ ht_descriptor_counts::DESCRIPTOR_COUNT_A_WIDTH }> {
        self.0.field()
    }
}

/// The key entry a frame's MPDU is sealed under when the frame is
/// protected: `PLCP1.KEY_ENTRY_INDEX`. Whether the MAC seals the frame is
/// the frame's Protected bit; the index names the entry only, so an open
/// frame carries any entry, entry 0 by convention.
///
/// SOURCE: every unprotected frame of the stand's runs went with entry 0
/// and no key in it; "no key entry" (status 4/16) arises only for a
/// protected frame (the S31 port knowledge row 41, tasks/158 runs 12-18).
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MacTxKey(MacKeyEntryIndex);

impl MacTxKey {
    /// The key entry `entry`.
    pub const fn entry(entry: MacKeyEntryIndex) -> Self {
        Self(entry)
    }

    /// The entry.
    pub const fn get(self) -> MacKeyEntryIndex {
        self.0
    }

    pub(super) const fn field(self) -> U32<{ plcp1::KEY_ENTRY_INDEX_WIDTH }> {
        const {
            if MacKeyEntryIndex::MAX > plcp1::KEY_ENTRY_INDEX_MAX {
                panic!("the key entry field holds every entry");
            }
        };
        // At most `MacKeyEntryIndex::MAX`, which the field holds.
        U32::field::<0>(self.0.get())
    }
}

/// The spatial reuse code of an HE SU PPDU's HE-SIG-A
/// (IEEE Std 802.11-2020, 27.3.11.7, Table 27-20).
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MacHeSpatialReuse(U32<{ he_su_signal_a1::SPATIAL_REUSE_WIDTH }>);

impl MacHeSpatialReuse {
    /// The code `code`.
    pub const fn code(code: U32<{ he_su_signal_a1::SPATIAL_REUSE_WIDTH }>) -> Self {
        Self(code)
    }

    pub(super) const fn field(self) -> U32<{ he_su_signal_a1::SPATIAL_REUSE_WIDTH }> {
        self.0
    }
}

/// The least octets from one MPDU's start to the next's in an A-MPDU, which
/// the three lanes of `PROTECTION` hold: the empty delimiters of its frames'
/// TX metadata entries are counted with the same number
/// (`BLOB_LIBPP_HE_DELIMITER_SPACING`,
/// `HIL_OPEN_HE20_MCS9_EMPTY_DELIMITERS_2026_07_29`).
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MacMinimumMpduLength(U32<{ protection::MINIMUM_MPDU_LENGTH_CBW20_WIDTH }>);

impl MacMinimumMpduLength {
    /// The width of its fields in bits.
    pub const WIDTH: u32 = protection::MINIMUM_MPDU_LENGTH_CBW20_WIDTH;

    /// The most octets its fields hold.
    pub const MAX: u32 = protection::MINIMUM_MPDU_LENGTH_CBW20_MAX;

    /// `octets` octets.
    pub const fn octets(octets: U32<{ protection::MINIMUM_MPDU_LENGTH_CBW20_WIDTH }>) -> Self {
        Self(octets)
    }

    /// The octets.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The octets as an HE PPDU's lanes hold them.
    pub(super) const fn field(self) -> U32<{ protection::MINIMUM_MPDU_LENGTH_CBW20_WIDTH }> {
        self.0
    }

    /// The octets as an HT PPDU's lanes hold them: at least the vendor's
    /// least value. No QoS MPDU is a shorter subframe (a delimiter, a header
    /// of 26 octets and an FCS), so it asks no empty delimiter.
    ///
    /// SOURCE: `BLOB_LIBPP_TRC_AMPDU_PARAM`: the spacing codes 0 to 4 are 20.
    pub(super) const fn ht_field(self) -> U32<{ protection::MINIMUM_MPDU_LENGTH_CBW20_WIDTH }> {
        const LEAST: U32<{ protection::MINIMUM_MPDU_LENGTH_CBW20_WIDTH }> = U32::constant::<20>();
        if self.0.get() < LEAST.get() {
            LEAST
        } else {
            self.0
        }
    }
}

/// Whether an HE PPDU uses dual carrier modulation (IEEE Std 802.11-2020,
/// 27.3.12.9).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacHeDcm {
    Off,
    On,
}

impl MacHeDcm {
    pub(super) const fn field(self) -> bool {
        matches!(self, Self::On)
    }
}

/// The word of a halfword, whole.
const fn word_of_u16(halfword: u16) -> u32 {
    let [low, high] = halfword.to_le_bytes();
    u32::from_le_bytes([low, high, 0, 0])
}

/// The low word of a machine word: the whole of it on the chip's 32-bit
/// harts; the field that takes it keeps its own width.
const fn word_of_usize(word: usize) -> u32 {
    let [b0, b1, b2, b3, ..] = word.to_le_bytes();
    u32::from_le_bytes([b0, b1, b2, b3])
}

#[cfg(test)]
mod tests;
