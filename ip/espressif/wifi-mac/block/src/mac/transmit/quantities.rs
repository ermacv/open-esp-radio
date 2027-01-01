//! The quantities of a queue program, each as its field's type: checked
//! once where it is made, so a program is whole and its writers take its
//! values as they are.
//!
//! A constructor that takes a bounded value of another width checks at
//! compile time, where it is monomorphized, that the field holds every
//! value of it.

use core::num::NonZeroU16;

use crate::registers::{
    config, data_length, entry_peer_control, he_su_signal_a1, he_su_signal_a2_length,
    ht_descriptor_counts, plcp1, protection,
};
use oer_portable_values_bounded::Length;
use oer_portable_values_bounded::bits::{U8, U16, U32};

use crate::mac::values::MacKeyEntryIndex;

/// The MIC the MAC appends after a frame's MPDU, by the frame's cipher.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxMic {
    /// An open frame: no MIC.
    None,
    /// CCMP-128: eight octets (IEEE 802.11-2024 12.5.2.2).
    Ccmp128,
}

/// The FCS behind an MPDU and its MIC: the MAC appends it to what it sends, and checks it of what it receives and
/// writes it to no buffer.
pub const FCS_BYTES: usize = 4;

/// The room after a buffer's MPDU: the longest MIC of [`TxMic`] and the
/// FCS the MAC appends.
pub const TX_TAIL_BYTES: usize = CCMP_MIC_BYTES + FCS_BYTES;

/// The octets of a CCMP-128 MIC (IEEE Std 802.11-2024, 12.5.2.2).
pub const CCMP_MIC_BYTES: usize = 8;

/// The PSDU of a frame in a buffer of `BYTES` octets of MPDU room: the
/// MPDU, its MIC and its FCS, which the MAC adds. At least the FCS and at
/// most [`Self::MAX`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxPsdu<const BYTES: usize>(Length<BYTES>, TxMic);

impl<const BYTES: usize> TxPsdu<BYTES> {
    /// The longest PSDU of the buffer: its MPDU room and the tail.
    pub const MAX: usize = BYTES + TX_TAIL_BYTES;

    /// The PSDU of an MPDU of `mpdu` octets with `mic`.
    pub const fn of(mpdu: Length<BYTES>, mic: TxMic) -> Self {
        Self(mpdu, mic)
    }

    /// The MPDU's octets.
    pub const fn mpdu(self) -> Length<BYTES> {
        self.0
    }

    /// The octets.
    pub const fn octets(self) -> usize {
        // At most the room and the tail: `Self::MAX`.
        let Self(mpdu, mic) = self;
        let mic = match mic {
            TxMic::None => 0,
            TxMic::Ccmp128 => CCMP_MIC_BYTES,
        };
        mpdu.get().saturating_add(FCS_BYTES).saturating_add(mic)
    }
}

/// The time a queue's chain may wait to go, in TU (1 024 µs): the queue
/// configuration's `TIMEOUT` field, `CONFIG[11:0]`.
///
/// SOURCE(esp32s31): `libpp[hal_mac_tx.o]::hal_mac_tx_config_timeout` (pinned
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

/// The LENGTH of a legacy PPDU's L-SIG: the PSDU's octets, its FCS
/// included (IEEE Std 802.11-2024, 17.3.4.4), `PLCP1`'s legacy signal.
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
/// (IEEE Std 802.11-2024, 19.3.9.4.3), never zero.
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
        let held = match octets.to_le_bytes() {
            [low, high, 0, 0] => u16::from_le_bytes([low, high]),
            _ => u16::MAX,
        };
        // An A-MPDU holds a delimiter, so it is not empty: one more than its
        // octets less one is its octets.
        Self(NonZeroU16::MIN.saturating_add(held.saturating_sub(1)))
    }

    /// The octets as HT-SIG's LENGTH holds them.
    pub const fn get(self) -> u16 {
        self.0.get()
    }

    /// The octets as `DATA_LENGTH.HT40_LENGTH` holds them, which is wider.
    pub(super) const fn ht40_field(self) -> U32<{ data_length::HT40_LENGTH_WIDTH }> {
        // The widening builds only while the field holds every halfword.
        U32::<{ u16::BITS }>::field::<0>(word_of_u16(self.0.get())).widen()
    }
}

/// The APEP_LENGTH of an HE SU PPDU: the octets of its A-MPDU before its
/// padding (IEEE Std 802.11-2024, 27.3.11.7), never zero.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MacHeApepLength(NonZeroU16);

impl MacHeApepLength {
    /// `octets` octets.
    pub const fn octets(octets: NonZeroU16) -> Self {
        Self(octets)
    }

    /// The S-MPDU of the PSDU a lay of the installation made: its delimiter's
    /// four octets and the PSDU as it is, no more than an aggregate counts of
    /// its last subframe. That subframe's padding to four octets is the MAC's:
    /// it goes in behind the reckoning of the PSDU's length, as far as that
    /// has room (IEEE Std 802.11-2024, 10.12.6). Counted here, the PPDU was
    /// broken on the air where the padding ended with the PSDU.
    ///
    /// SOURCE(esp32s31): HW_WIFIMAC_S_MPDU_BY_ITS_PADDED_LENGTH_BREAKS_20261231. The vendor counts
    /// the padding: complete `libpp[pp_he.o]::ppCalTxHESMPDULength` (`0x58`
    /// bytes).
    ///
    /// A buffer of one octet more than the length holds does not build:
    ///
    /// ```compile_fail,E0080
    /// use oer_ip_espressif_wifi_mac_block::{MacHeApepLength, TxMic, TxPsdu};
    /// use oer_portable_values_bounded::Length;
    /// let _ = MacHeApepLength::of_smpdu(TxPsdu::<65_520>::of(Length::ZERO, TxMic::None));
    /// ```
    pub fn of_smpdu<const BYTES: usize>(psdu: TxPsdu<BYTES>) -> Self {
        const {
            if TxPsdu::<BYTES>::MAX > u16::MAX as usize - 4 {
                panic!("the APEP length holds the S-MPDU of every PSDU of the buffer");
            }
        };
        // Four octets more than the PSDU, which fits by the check.
        let [low, high, ..] = psdu.octets().to_le_bytes();
        // The delimiter's four octets are one and three more.
        Self(
            NonZeroU16::MIN.saturating_add(
                u16::from_le_bytes([low, high])
                    .saturating_add(3)
                    .saturating_add(
                        crate::PLACE.load(core::sync::atomic::Ordering::SeqCst) as u16 * 4,
                    ),
            ),
        )
    }

    /// The octets of an A-MPDU, delimiters and padding included, its last
    /// subframe unfilled. Its sender bounds it by the recipient's Maximum
    /// A-MPDU Length and by the rate's longest; one past the field, which it
    /// never makes, reads as the longest.
    pub const fn of_ampdu(octets: u32) -> Self {
        Self(MacHtLength::of_ampdu(octets).0)
    }

    /// The octets.
    pub const fn get(self) -> u16 {
        self.0.get()
    }

    /// The octets as `HE_SU_SIGNAL_A2_LENGTH.APEP_LENGTH` holds them, which is wider: that the MAC
    /// sends more than a halfword tells was not seen.
    pub(super) const fn field(self) -> U32<{ he_su_signal_a2_length::APEP_LENGTH_WIDTH }> {
        // The widening builds only while the field holds every halfword.
        U32::<{ u16::BITS }>::field::<0>(word_of_u16(self.0.get())).widen()
    }
}

/// The number of descriptors of an A-MPDU, one an MPDU: the queue's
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

/// The key entry a frame's MPDU is sealed under when the frame is
/// protected: `PLCP1.KEY_ENTRY_INDEX`. Whether the MAC seals the frame is
/// the frame's Protected bit; the index names the entry only, so an open
/// frame carries any entry, entry 0 by convention.
///
/// SOURCE(esp32s31): open frames that named entry 0 went in clear while a group's key lay in
/// it beside a pairwise one in entry 4, as a joined station holds them
/// (HW_WIFIMAC_TX_OPEN_OVER_A_GROUP_KEY_20261225), and with no key in it in every
/// other run of the stand; "no key entry" (status 4/16) arises only for a
/// protected frame (HW_WIFIMAC_TX_ENTRY_REQUIRED_20261117).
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
            if entry_peer_control::COUNT > 1 << plcp1::KEY_ENTRY_INDEX_WIDTH {
                panic!("the key entry field holds every entry");
            }
        };
        // Below the table's count, which the field holds.
        U32::field::<0>(self.0.to_u32())
    }
}

/// The spatial reuse code of an HE SU PPDU's HE-SIG-A
/// (IEEE Std 802.11-2024, 27.3.11.7, Table 27-23).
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
    /// SOURCE(esp32s31): `BLOB_LIBPP_TRC_AMPDU_PARAM`: the spacing codes 0 to 4 are 20.
    pub(super) const fn ht_field(self) -> U32<{ protection::MINIMUM_MPDU_LENGTH_CBW20_WIDTH }> {
        const LEAST: U32<{ protection::MINIMUM_MPDU_LENGTH_CBW20_WIDTH }> = U32::constant::<20>();
        if self.0.get() < LEAST.get() {
            LEAST
        } else {
            self.0
        }
    }
}

/// Whether an HE PPDU uses dual carrier modulation (IEEE Std 802.11-2024,
/// 27.3.12.15).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacHeDcm {
    Off,
    On,
}

impl MacHeDcm {
    pub(super) const fn field(self) -> U32<1> {
        match self {
            Self::Off => U32::ZERO,
            Self::On => U32::constant::<1>(),
        }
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
