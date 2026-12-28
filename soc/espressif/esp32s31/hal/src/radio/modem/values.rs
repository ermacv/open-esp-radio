//! Value domains of the recovered modem and PHY operations.
#![forbid(unsafe_code)]

// SOURCE: complete rev0 ROM phy_force_pwr_index.
/// Six-bit transmit-power table index accepted by complete rev0 ROM phy_force_pwr_index.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PhyForcedPowerIndex(
    oer_portable_values_bounded::bits::U32<
        {
            oer_ip_espressif_fe_block::registers::table_memory_index_source::FORCED_POWER_INDEX_WIDTH
        },
    >,
);
impl PhyForcedPowerIndex {
    pub const MIN: u32 = 0x00000000;
    pub const MAX: u32 =
        oer_ip_espressif_fe_block::registers::table_memory_index_source::FORCED_POWER_INDEX_MAX;

    /// Construct a value only when it lies in the reviewed inclusive range.
    pub const fn new(value: u32) -> Option<Self> {
        match oer_portable_values_bounded::bits::U32::new(value) {
            Ok(field) => Some(Self(field)),
            Err(_) => None,
        }
    }

    /// Return the checked numeric value.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The value's field.
    pub const fn field(
        self,
    ) -> oer_portable_values_bounded::bits::U32<
        {
            oer_ip_espressif_fe_block::registers::table_memory_index_source::FORCED_POWER_INDEX_WIDTH
        },
    > {
        self.0
    }
}

// The HAL domains fit the generated accessor argument widths without narrowing.
const _: () = {
    if !(PhyForcedPowerIndex::MAX == oer_portable_values_bounded::bits::U32::<6>::MAX) {
        panic!(
            "build-time check: PhyForcedPowerIndex::MAX == oer_portable_values_bounded::bits::U32::<6>::MAX"
        )
    };
};
