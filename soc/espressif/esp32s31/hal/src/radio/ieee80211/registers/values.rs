//! The value domains of the Wi-Fi MAC register operations: bounded
//! indices, identifiers and reviewed images their callers pass in.
//!
//! Each type admits only the values its operation's fields take; the
//! operations turn them into the generated accessors' field values.

/// The MAC interface selector: the model's `INTERFACE` dictionary, which
/// every interface field of the MAC takes.
pub use oer_ip_espressif_wifi_mac_block::registers::dictionaries::Interface as MacInterface;

/// Reviewed writable images for the MAC interrupt-enable register.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacInterruptMask(u32);

impl MacInterruptMask {
    /// Keep every MAC interrupt source disabled.
    pub const NONE: Self = Self(0x00000000);
    /// Station primary mask: the vendor's head's, with TX queue collision
    /// disabled; INT1 is separate.
    /// SOURCE: BLOB_LIBPP_HAL_INIT_MASK_20261224.
    pub const STATION: Self = Self(0x19a848e0);

    /// Combine reviewed writable values.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Test whether all bits in `other` are present.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Read-only numeric image for diagnostics.
    /// There is intentionally no inverse integer constructor.
    pub const fn bits(self) -> u32 {
        self.0
    }
}

impl core::ops::BitOr for MacInterruptMask {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

/// Reviewed CSI append selector in a captured RX/CSI control image.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct WifiRxCsiControlMask(u32);

impl WifiRxCsiControlMask {
    /// CSI appending enabled by hal_mac_set_csi.
    pub const APPEND: Self = Self(
        oer_ip_espressif_wifi_mac_block::registers::rx_csi_control::CsiAppendEnable::Enabled
            .register_bits(),
    );

    /// Combine reviewed writable values.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Test whether all bits in `other` are present.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Read-only numeric image for diagnostics.
    /// There is intentionally no inverse integer constructor.
    pub const fn bits(self) -> u32 {
        self.0
    }
}

impl core::ops::BitOr for WifiRxCsiControlMask {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

/// The low twenty address bits of a Wi-Fi DMA descriptor that the RX walker cursors and the TX queue head hold.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct WifiDescriptorAddressLow(u32);

impl WifiDescriptorAddressLow {
    pub const MIN: u32 = 0x00000000;
    pub const MAX: u32 =
        oer_ip_espressif_wifi_mac_block::registers::control_n::DESCRIPTOR_ADDRESS_LOW_MAX;

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        if value <= Self::MAX {
            Some(Self(value))
        } else {
            None
        }
    }

    /// The value of a 20-bit field, which the range holds whole.
    pub const fn from_bits(
        bits: oer_portable_values_bounded::bits::U32<
            { oer_ip_espressif_wifi_mac_block::registers::control_n::DESCRIPTOR_ADDRESS_LOW_WIDTH },
        >,
    ) -> Self {
        Self(bits.get())
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Non-zero eleven-bit association identifier accepted by the reviewed HE association transaction.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacAssociationId(
    oer_portable_values_bounded::bits::U32<
        { oer_ip_espressif_wifi_mac_block::registers::bssid_high::ASSOCIATION_ID_WIDTH },
    >,
);

impl MacAssociationId {
    pub const MIN: u32 = 0x00000001;
    pub const MAX: u32 = oer_ip_espressif_wifi_mac_block::registers::bssid_high::ASSOCIATION_ID_MAX;

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        if value >= Self::MIN && value <= Self::MAX {
            match oer_portable_values_bounded::bits::U32::new(value) {
                Ok(field) => Some(Self(field)),
                Err(_) => None,
            }
        } else {
            None
        }
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The value as its register field.
    pub const fn field(
        self,
    ) -> oer_portable_values_bounded::bits::U32<
        { oer_ip_espressif_wifi_mac_block::registers::bssid_high::ASSOCIATION_ID_WIDTH },
    > {
        self.0
    }
}

/// Three-bit minimum MPDU start-spacing value accepted by the reviewed HE association transaction.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacMinimumMpduStartSpacing(
    oer_portable_values_bounded::bits::U32<
        {
            oer_ip_espressif_wifi_mac_block::registers::bssid_high::MINIMUM_MPDU_START_SPACING_WIDTH
        },
    >,
);

impl MacMinimumMpduStartSpacing {
    pub const MIN: u32 = 0x00000000;
    pub const MAX: u32 =
        oer_ip_espressif_wifi_mac_block::registers::bssid_high::MINIMUM_MPDU_START_SPACING_MAX;

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        if value <= Self::MAX {
            match oer_portable_values_bounded::bits::U32::new(value) {
                Ok(field) => Some(Self(field)),
                Err(_) => None,
            }
        } else {
            None
        }
    }

    /// The value of a 3-bit field, which the range holds whole.
    pub const fn from_bits(
        bits: oer_portable_values_bounded::bits::U32<
            {
                oer_ip_espressif_wifi_mac_block::registers::bssid_high::MINIMUM_MPDU_START_SPACING_WIDTH
            },
        >,
    ) -> Self {
        Self(bits)
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The value as its register field.
    pub const fn field(
        self,
    ) -> oer_portable_values_bounded::bits::U32<
        {
            oer_ip_espressif_wifi_mac_block::registers::bssid_high::MINIMUM_MPDU_START_SPACING_WIDTH
        },
    > {
        self.0
    }
}

/// Three-bit Default PE Duration accepted by complete hal_he_set_default_pe.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacHeDefaultPacketExtensionDuration(
    oer_portable_values_bounded::bits::U32<
        {
            oer_ip_espressif_wifi_mac_block::registers::he_default_control::DEFAULT_PE_DURATION_WIDTH
        },
    >,
);

impl MacHeDefaultPacketExtensionDuration {
    pub const MIN: u32 = 0x00000000;
    pub const MAX: u32 =
        oer_ip_espressif_wifi_mac_block::registers::he_default_control::DEFAULT_PE_DURATION_MAX;

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        if value <= Self::MAX {
            match oer_portable_values_bounded::bits::U32::new(value) {
                Ok(field) => Some(Self(field)),
                Err(_) => None,
            }
        } else {
            None
        }
    }

    /// The value of a 3-bit field, which the range holds whole.
    pub const fn from_bits(
        bits: oer_portable_values_bounded::bits::U32<
            {
                oer_ip_espressif_wifi_mac_block::registers::he_default_control::DEFAULT_PE_DURATION_WIDTH
            },
        >,
    ) -> Self {
        Self(bits)
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The value as its register field.
    pub const fn field(
        self,
    ) -> oer_portable_values_bounded::bits::U32<
        {
            oer_ip_espressif_wifi_mac_block::registers::he_default_control::DEFAULT_PE_DURATION_WIDTH
        },
    > {
        self.0
    }
}

/// Five-bit nominal packet-padding duration accepted by the reviewed HE peer transaction.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacHePacketPaddingDuration(
    oer_portable_values_bounded::bits::U32<
        { oer_ip_espressif_wifi_mac_block::registers::he_packet_padding::BPSK_DURATION_WIDTH },
    >,
);

impl MacHePacketPaddingDuration {
    pub const MIN: u32 = 0x00000000;
    pub const MAX: u32 =
        oer_ip_espressif_wifi_mac_block::registers::he_packet_padding::BPSK_DURATION_MAX;

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        if value <= Self::MAX {
            match oer_portable_values_bounded::bits::U32::new(value) {
                Ok(field) => Some(Self(field)),
                Err(_) => None,
            }
        } else {
            None
        }
    }

    /// The value of a 5-bit field, which the range holds whole.
    pub const fn from_bits(
        bits: oer_portable_values_bounded::bits::U32<
            { oer_ip_espressif_wifi_mac_block::registers::he_packet_padding::BPSK_DURATION_WIDTH },
        >,
    ) -> Self {
        Self(bits)
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The value as its register field.
    pub const fn field(
        self,
    ) -> oer_portable_values_bounded::bits::U32<
        { oer_ip_espressif_wifi_mac_block::registers::he_packet_padding::BPSK_DURATION_WIDTH },
    > {
        self.0
    }
}

/// One of the eight reverse-addressed ordinary receive BlockAck hardware banks.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacRxBlockAckEntryIndex(u32);

impl MacRxBlockAckEntryIndex {
    pub const MIN: u32 = 0x00000000;
    pub const MAX: u32 =
        oer_ip_espressif_wifi_mac_block::registers::rx_block_ack_entry_control::COUNT as u32 - 1;

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        if value <= Self::MAX {
            Some(Self(value))
        } else {
            None
        }
    }

    /// The value of a 3-bit field, which the range holds whole.
    pub const fn from_bits(bits: oer_portable_values_bounded::bits::U32<3>) -> Self {
        Self(bits.get())
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// One of the eight extra-SoftAP receive BlockAck entries selected through the shared staging window.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacExtraSoftApRxBlockAckEntryIndex(
    oer_portable_values_bounded::bits::U32<
        {
            oer_ip_espressif_wifi_mac_block::registers::extra_softap_rx_block_ack_control::INDEX_WIDTH
        },
    >,
);

impl MacExtraSoftApRxBlockAckEntryIndex {
    pub const MIN: u32 = 0x00000000;
    pub const MAX: u32 =
        oer_ip_espressif_wifi_mac_block::registers::rx_block_ack_entry_control::COUNT as u32 - 1;

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        if value <= Self::MAX {
            match oer_portable_values_bounded::bits::U32::new(value) {
                Ok(field) => Some(Self(field)),
                Err(_) => None,
            }
        } else {
            None
        }
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The value as its register field.
    pub const fn field(
        self,
    ) -> oer_portable_values_bounded::bits::U32<
        {
            oer_ip_espressif_wifi_mac_block::registers::extra_softap_rx_block_ack_control::INDEX_WIDTH
        },
    > {
        self.0
    }
}

/// Four-bit traffic identifier encoded by the reviewed receive BlockAck transaction.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacRxBlockAckTid(
    oer_portable_values_bounded::bits::U32<
        { oer_ip_espressif_wifi_mac_block::registers::rx_block_ack_entry_control::TID_WIDTH },
    >,
);

impl MacRxBlockAckTid {
    pub const MIN: u32 = 0x00000000;
    pub const MAX: u32 =
        oer_ip_espressif_wifi_mac_block::registers::rx_block_ack_entry_control::TID_MAX;

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        if value <= Self::MAX {
            match oer_portable_values_bounded::bits::U32::new(value) {
                Ok(field) => Some(Self(field)),
                Err(_) => None,
            }
        } else {
            None
        }
    }

    /// The value of a 4-bit field, which the range holds whole.
    pub const fn from_bits(
        bits: oer_portable_values_bounded::bits::U32<
            { oer_ip_espressif_wifi_mac_block::registers::rx_block_ack_entry_control::TID_WIDTH },
        >,
    ) -> Self {
        Self(bits)
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The value as its register field.
    pub const fn field(
        self,
    ) -> oer_portable_values_bounded::bits::U32<
        { oer_ip_espressif_wifi_mac_block::registers::rx_block_ack_entry_control::TID_WIDTH },
    > {
        self.0
    }
}

/// Twelve-bit starting sequence encoded by the reviewed receive BlockAck transaction.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacRxBlockAckStartingSequence(
    oer_portable_values_bounded::bits::U32<
        {
            oer_ip_espressif_wifi_mac_block::registers::rx_block_ack_entry_current_sequence::SEQUENCE_WIDTH
        },
    >,
);

impl MacRxBlockAckStartingSequence {
    pub const MIN: u32 = 0x00000000;
    pub const MAX: u32 =
        oer_ip_espressif_wifi_mac_block::registers::rx_block_ack_entry_current_sequence::SEQUENCE_MAX;

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        if value <= Self::MAX {
            match oer_portable_values_bounded::bits::U32::new(value) {
                Ok(field) => Some(Self(field)),
                Err(_) => None,
            }
        } else {
            None
        }
    }

    /// The value of a 12-bit field, which the range holds whole.
    pub const fn from_bits(
        bits: oer_portable_values_bounded::bits::U32<
            {
                oer_ip_espressif_wifi_mac_block::registers::rx_block_ack_entry_current_sequence::SEQUENCE_WIDTH
            },
        >,
    ) -> Self {
        Self(bits)
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The value as its register field.
    pub const fn field(
        self,
    ) -> oer_portable_values_bounded::bits::U32<
        {
            oer_ip_espressif_wifi_mac_block::registers::rx_block_ack_entry_current_sequence::SEQUENCE_WIDTH
        },
    > {
        self.0
    }
}

/// Non-zero seven-bit receive BlockAck window accepted by the reviewed transaction.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacRxBlockAckWindow(
    oer_portable_values_bounded::bits::U32<
        {
            oer_ip_espressif_wifi_mac_block::registers::rx_block_ack_entry_peer_tail_and_policy::WINDOW_WIDTH
        },
    >,
);

impl MacRxBlockAckWindow {
    pub const MIN: u32 = 0x00000001;
    pub const MAX: u32 =
        oer_ip_espressif_wifi_mac_block::registers::rx_block_ack_entry_peer_tail_and_policy::WINDOW_MAX;

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        if value >= Self::MIN && value <= Self::MAX {
            match oer_portable_values_bounded::bits::U32::new(value) {
                Ok(field) => Some(Self(field)),
                Err(_) => None,
            }
        } else {
            None
        }
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The value as its register field.
    pub const fn field(
        self,
    ) -> oer_portable_values_bounded::bits::U32<
        {
            oer_ip_espressif_wifi_mac_block::registers::rx_block_ack_entry_peer_tail_and_policy::WINDOW_WIDTH
        },
    > {
        self.0
    }
}

/// Low 26-bit station-TBTT target image formed from station TSF bits 35:10 by complete hal_set_sta_tbtt.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StationTbttTargetBits35To10(u32);

impl StationTbttTargetBits35To10 {
    pub const MIN: u32 = 0x00000000;
    pub const MAX: u32 = oer_soc_espressif_esp32s31_pac::modem_pwr::target::TSF_BITS_35_10_MAX;

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        if value <= Self::MAX {
            Some(Self(value))
        } else {
            None
        }
    }

    /// The value of a 26-bit field, which the range holds whole.
    pub const fn from_bits(bits: oer_portable_values_bounded::bits::U32<26>) -> Self {
        Self(bits.get())
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Register-specific event image written to the MAC interrupt clear register.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacInterruptClearImage(u32);

impl MacInterruptClearImage {
    /// Wrap one register-specific opaque value.
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    /// Return the opaque numeric image.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Low word of one station TSF value; sequencing remains owned by the station-TSF capability.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StationTsfLowWord(u32);

impl StationTsfLowWord {
    /// Wrap one register-specific opaque value.
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    /// Return the opaque numeric image.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// High word of one station TSF value; sequencing remains owned by the station-TSF capability.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StationTsfHighWord(u32);

impl StationTsfHighWord {
    /// Wrap one register-specific opaque value.
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    /// Return the opaque numeric image.
    pub const fn get(self) -> u32 {
        self.0
    }
}
