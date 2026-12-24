//! The bounded values that the MAC's operations share: a queue, a key entry, a
//! color, a count.

use oer_portable_values_bounded::{Index, bits::U32};

use crate::registers::{
    control_n, dictionaries::Interface, entry_peer_control, multi_bssid_control, plcp1, pti,
    queue_control,
};

oer_portable_values_bounded::members! {
    /// One of the four ordinary Wi-Fi transmit queues accepted by complete hal_set_tx_pti.
    #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
    #[repr(u8)]
    pub enum MacTxQueueIndex {
        Zero,
        One,
        Two,
        Three,
    }
}

impl MacTxQueueIndex {
    pub const ALL: [Self; 4] = [Self::Zero, Self::One, Self::Two, Self::Three];

    pub const fn new(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::Zero),
            1 => Some(Self::One),
            2 => Some(Self::Two),
            3 => Some(Self::Three),
            _ => None,
        }
    }

    /// Fixed queue identities are checked during monomorphization.
    ///
    /// ```compile_fail
    /// use oer_ip_espressif_wifi_mac_block::MacTxQueueIndex;
    /// const INVALID: MacTxQueueIndex = MacTxQueueIndex::constant::<4>();
    /// ```
    pub const fn constant<const QUEUE: u8>() -> Self {
        const {
            match Self::new(QUEUE as u32) {
                Some(queue) => queue,
                None => panic!("ordinary TX queue is out of range"),
            }
        }
    }

    pub const fn from_bits(bits: U32<2>) -> Self {
        match bits.get() {
            0 => Self::Zero,
            1 => Self::One,
            2 => Self::Two,
            _ => Self::Three,
        }
    }

    pub const fn get(self) -> u32 {
        self as u32
    }

    /// The queue's element of the eight HE control words, whose upper half is
    /// the ordinary queues' in reverse.
    pub(super) const fn he_control(self) -> Index<{ queue_control::COUNT }> {
        match self {
            Self::Zero => Index::constant::<7>(),
            Self::One => Index::constant::<6>(),
            Self::Two => Index::constant::<5>(),
            Self::Three => Index::constant::<4>(),
        }
    }

    /// The queue's element of the arrays of four: the banks lie in reverse.
    pub const fn bank(self) -> Index<{ control_n::COUNT }> {
        match self {
            Self::Zero => Index::constant::<3>(),
            Self::One => Index::constant::<2>(),
            Self::Two => Index::constant::<1>(),
            Self::Three => Index::constant::<0>(),
        }
    }
}
impl From<MacTxQueueIndex> for usize {
    fn from(queue: MacTxQueueIndex) -> Self {
        queue as usize
    }
}
const _: () = {
    if control_n::COUNT != MacTxQueueIndex::ALL.len() {
        panic!("ordinary queue identities must cover the generated geometry");
    }
};

/// Twelve-bit descriptor metadata count published by complete hal_set_tx_pti.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacTxPtiCount(U32<{ pti::COUNT_WIDTH }>);

impl MacTxPtiCount {
    pub const MIN: u32 = 0x00000000;
    pub const MAX: u32 = pti::COUNT_MAX;

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        match U32::new(value) {
            Ok(bits) => Some(Self(bits)),
            Err(_) => None,
        }
    }

    /// The value of a 12-bit field, which the range holds whole.
    pub const fn from_bits(bits: U32<{ pti::COUNT_WIDTH }>) -> Self {
        Self(bits)
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The count as the PTI word's `COUNT` field holds it.
    pub const fn field(self) -> U32<{ pti::COUNT_WIDTH }> {
        self.0
    }
}

/// One of the twenty-five hardware crypto-table entries accepted by the reviewed MAC key transactions.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacKeyEntryIndex(u32);

impl MacKeyEntryIndex {
    pub const MIN: u32 = 0x00000000;
    /// The first entry, which an open frame names (`MacTxKey`).
    pub const ZERO: Self = Self(0);
    pub const MAX: u32 = last(entry_peer_control::COUNT);

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        if value <= Self::MAX {
            Some(Self(value))
        } else {
            None
        }
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Six-bit BSS color accepted by the reviewed HE BSSID lifecycle transaction.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacHeBssColor(U32<{ multi_bssid_control::BSS_COLOR_WIDTH }>);

impl MacHeBssColor {
    pub const MIN: u32 = 0x00000000;
    pub const MAX: u32 = multi_bssid_control::BSS_COLOR_MAX;

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        if value <= Self::MAX {
            match U32::new(value) {
                Ok(field) => Some(Self(field)),
                Err(_) => None,
            }
        } else {
            None
        }
    }

    /// The value of a 6-bit field, which the range holds whole.
    pub const fn from_bits(bits: U32<{ multi_bssid_control::BSS_COLOR_WIDTH }>) -> Self {
        Self(bits)
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The value as its register field.
    pub const fn field(self) -> U32<{ multi_bssid_control::BSS_COLOR_WIDTH }> {
        self.0
    }
}

/// The interface's selector in a TX queue's `PLCP1.BSSID_SELECT`, which the
/// model leaves a number: the HAL writes the interface's own value there.
///
/// SOURCE(esp32s31): `libpp[hal_mac_tx.o]::mac_tx_set_plcp1+0x38..0x46` (pinned
/// `esp32-wifi-lib@f856b5db`, `libpp.a` SHA-256 `4b9cd74b…`) stores bits
/// 24:17 from one byte of the frame's control block (`+0x10`): the key
/// entry index in its low six bits, this selector in its top two;
/// `libpp[hal_debug.o]::dbg_read_key_entry` prints bits 24:23 as
/// `bssid_sel`. The vendor's station frames carry zero there
/// (`HIL_VENDOR_HE20_MCS0_DCM_RAW_2026_07_29`, PLCP1 `0x0401a000`). That
/// the selector is the interface's value for every interface is the HAL's
/// reading, not a vendor record: no capture of an access point's frame
/// establishes selector one.
pub(crate) const fn interface_bssid_select(
    interface: Interface,
) -> U32<{ plcp1::BSSID_SELECT_WIDTH }> {
    match interface {
        Interface::Station => U32::constant::<0>(),
        Interface::AccessPoint => U32::constant::<1>(),
        Interface::Context2 => U32::constant::<2>(),
        Interface::Context3 => U32::constant::<3>(),
    }
}

/// The index of the last of `count` elements.
const fn last(count: usize) -> u32 {
    let [b0, b1, b2, b3, ..] = count.to_le_bytes();
    u32::from_le_bytes([b0, b1, b2, b3]).saturating_sub(1)
}

#[cfg(test)]
mod tests;
