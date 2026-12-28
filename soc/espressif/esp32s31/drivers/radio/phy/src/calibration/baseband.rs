//! Rust-owned slices of the ESP32-S31 baseband cold initializer.
//!
//! The pinned parent is `libphy.a[phy_init.o]::phy_bb_init`, size `0x18e`.
//! This module is built from its children as procedures. It must not grow a
//! generic "call vendor calibration" action: every child is either pure Rust
//! state or an explicit I2C, MMIO, observation or timer step.
//!
//! One child is `libphy.a[phy_tx_gain.o]::phy_set_tx_cfr_mem`, size `0x76`,
//! called by the parent with exactly 32 entries: [`tx_cfr`]. It reads
//! `TABLE_MEMORY_INDEX_SOURCE.BASE_INDEX` once, then performs four MMIO
//! accesses per entry. It has no wait, delay or hardware-dependent exit.

use crate::{
    calibration::iq::IqCorrection,
    rx::{
        dc_offset::ReceiveDcPair,
        gain_calibration::{EncodedReceiveGain, ReceiveGainWord},
    },
};
pub use oer_ip_espressif_fe_block::pbus_memory::PhyGainMemoryEntry;
use oer_portable_values_bounded::Index;

/// The TX CFR table's length: `phy_bb_init` calls
/// `phy_set_tx_cfr_mem(32)`.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_TX_CFR_MEM (its one caller, `phy_bb_init`,
/// passes 32).
pub const TX_CFR_ENTRIES: usize = 32;

/// How many of the table's first entries hold [`TX_CFR_PREFIX_VALUE`]; the
/// rest hold zero.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_TX_CFR_MEM (the body's comparison of the
/// entry's number with 10).
const TX_CFR_PREFIX_ENTRIES: usize = 10;

/// The value of the table's prefix entries, `DATA_0` whole (the word has no
/// fields in the model).
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_TX_CFR_MEM (the constant the body stores for
/// the prefix).
const TX_CFR_PREFIX_VALUE: u32 = 0x0000_0e13;

/// The word of the TX CFR table's entry at `place`.
pub const fn tx_cfr_data(place: Index<TX_CFR_ENTRIES>) -> u32 {
    if place.get() < TX_CFR_PREFIX_ENTRIES {
        TX_CFR_PREFIX_VALUE
    } else {
        0
    }
}

/// `phy_set_tx_cfr_mem(32)`, whole: the table memory's base index read
/// once, then every entry of the table in order, its word at the base plus
/// its place. Nothing waits and nothing can fail.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_TX_CFR_MEM.
pub fn tx_cfr(registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess) {
    let base =
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(registers).table_base_index();
    for place in Index::<TX_CFR_ENTRIES>::every() {
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus_memory(registers)
            .write_tx_cfr_entry(tx_cfr_data(place), base.after(place.to_u8()));
    }
}
/// Hardware initialization count/limit used by `phy_reg_init`: not either
/// generated gain bank's final valid index.
pub const PHY_RX_TABLE_ENTRY_COUNT: u8 = 0x4f;

/// The last index of a receive gain table as the register init takes it: at most
/// [`PHY_RX_TABLE_ENTRY_COUNT`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TableLimit(u8);

impl TableLimit {
    /// The RX table's entry count, before the RX gain made the tables.
    pub(crate) const ENTRIES: Self = Self(PHY_RX_TABLE_ENTRY_COUNT);

    /// `last`, capped at the entry count.
    ///
    /// SOURCE(esp32s31): libphy `phy_set_rx_gain_table`.
    pub(crate) const fn of(last: Index<PHY_WIFI_RX_GAIN_GENERATED_CAPACITY>) -> Self {
        let last = last.to_u8();
        Self(if last < PHY_RX_TABLE_ENTRY_COUNT {
            last
        } else {
            PHY_RX_TABLE_ENTRY_COUNT
        })
    }

    /// The limit.
    pub const fn get(self) -> u8 {
        self.0
    }

    /// The limit `value`, for a test.
    #[cfg(test)]
    pub(crate) const fn number(value: u8) -> Self {
        Self(value)
    }
}

/// The RX table's init: its entry count, which the vendor also stores as
/// both last indices before the RX gain replaces them.
pub(crate) const RX_TABLE_INIT: PhyRxTableInitParameters = PhyRxTableInitParameters {
    wifi: TableLimit::ENTRIES,
};

/// The register init after the RX gain: the generated tables' last
/// indices, as the RX gain stores them; constants of the build.
pub(crate) const REGISTER_INIT: PhyRegisterInitParameters = PhyRegisterInitParameters {
    wifi: crate::rx::gain::WIFI_TABLE_LIMIT,
    shared: crate::rx::gain::SHARED_TABLE_LIMIT,
};
pub const PHY_WIFI_RX_GAIN_GENERATED_CAPACITY: usize = 0x55;

// Pinned `libphy.a[phy_rx_gain.o]` `.rodata` and stack initializers used by
// `phy_set_rx_gain_table(0x985, 0)`. Keep these byte-oriented: the ROM
// generator deliberately reads signed adjustment bytes from the latter two
// objects and aligned halfwords from the first two.
const PHY_RX_GAIN_BASE_BANK_0: [ReceiveGainWord; 8] =
    ReceiveGainWord::table([0x40, 0x41, 0x43, 0x6e, 0x78, 0x79, 0x7b, 0x7f]);
const PHY_RX_GAIN_BASE_BANK_1: [ReceiveGainWord; 11] = ReceiveGainWord::table([
    0x40, 0x41, 0x42, 0x43, 0x6e, 0x78, 0x79, 0x7b, 0x027f, 0x017f, 0x007f,
]);
const PHY_RX_GAIN_ADVANCE_BANK_0: [i8; 8] = [8, 8, 10, 8, 5, 7, 6, 0];
const PHY_RX_GAIN_ADVANCE_BANK_1: [i8; 11] = [6, 5, 5, 5, 7, 5, 7, 7, 5, 4, 0];
const PHY_RX_GAIN_THRESHOLD_BANK_0: [u8; 8] = [3, 5, 3, 9, 12, 12, 12, 10];
const PHY_RX_GAIN_THRESHOLD_BANK_1: [u8; 11] = [0; 11];
const PHY_RX_GAIN_LOW_FIELD: [u16; 7] = [0, 0x20, 0x30, 0x38, 0x3c, 0x3e, 0x3f];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxGainBank {
    Wifi,
    Shared,
}

/// The base gain of a generated word, in its bank.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyRxGainSource {
    Wifi(Index<{ PHY_RX_GAIN_BASE_BANK_0.len() }>),
    Shared(Index<{ PHY_RX_GAIN_BASE_BANK_1.len() }>),
}

impl PhyRxGainSource {
    /// The base gain `index` of `bank`, if the bank has one.
    const fn of(bank: PhyRxGainBank, index: usize) -> Option<Self> {
        match bank {
            PhyRxGainBank::Wifi => match Index::new(index) {
                Ok(position) => Some(Self::Wifi(position)),
                Err(_) => None,
            },
            PhyRxGainBank::Shared => match Index::new(index) {
                Ok(position) => Some(Self::Shared(position)),
                Err(_) => None,
            },
        }
    }
}

/// The entry `index` of `table`, if it has one: a read made where a
/// table is built at compile time.
const fn entry<T: Copy>(table: &[T], index: usize) -> Option<T> {
    match table.split_at_checked(index) {
        Some((_, [value, ..])) => Some(*value),
        _ => None,
    }
}

/// A position in a generated gain table.
pub(crate) type PhyRxGainEntry = Index<PHY_WIFI_RX_GAIN_GENERATED_CAPACITY>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyGeneratedRxGainTable {
    pub words: [EncodedReceiveGain; PHY_WIFI_RX_GAIN_GENERATED_CAPACITY],
    /// The base gain each word came from.
    sources: [PhyRxGainSource; PHY_WIFI_RX_GAIN_GENERATED_CAPACITY],
    /// Highest valid generated index, matching the return value of ROM
    /// `phy_gen_rx_gain_table`.
    pub last: PhyRxGainEntry,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxGainMemoryParameters {
    pub wifi_auxiliary: IqCorrection,
}

/// Reproduce one complete `phy_wr_rx_gain_mem_new` output record.
///
/// The two hardware-clock/PBus wrappers around the reference loop are
/// sequenced by its caller. This function contains the entire per-entry
/// arithmetic and borrows all calibration inputs from their owning PHY epoch.
pub fn phy_generated_rx_gain_memory_entry(
    tables: &crate::rx::gain_calibration::PhyRxGainTables,
    parameters: PhyRxGainMemoryParameters,
    bank: PhyRxGainBank,
    table: &PhyGeneratedRxGainTable,
    index: PhyRxGainEntry,
) -> PhyGainMemoryEntry {
    let encoded = index.read(&table.words);
    let source = index.read(&table.sources);
    let index_dc = match source {
        PhyRxGainSource::Wifi(source) => source.read(&tables.wifi_index_dc),
        PhyRxGainSource::Shared(source) => source.read(&tables.shared_index_dc),
    };
    // `phy_get_rxbb_dc_new` selects the fine pair of the population of
    // entry bits 4..=9, saturated at the last fine code. The vendor publisher
    // discards it for the shared bank, whose per-gain radio DC values still
    // come from shared_index_dc.
    let selected_bits = encoded.fine_bits();
    let fine = crate::rx::gain_calibration::FinePosition::clamped(selected_bits)
        .read(&tables.wifi_fine_dc);
    let dc = match bank {
        PhyRxGainBank::Wifi => fine,
        PhyRxGainBank::Shared => ReceiveDcPair::MIDDLE,
    };
    let auxiliary = match bank {
        PhyRxGainBank::Wifi => parameters.wifi_auxiliary,
        PhyRxGainBank::Shared => IqCorrection::NONE,
    };
    let mixer_digital_gain: u8 = match source {
        PhyRxGainSource::Wifi(_) => 7,
        PhyRxGainSource::Shared(source) => {
            source.read(&crate::rx::gain_calibration::SHARED_MIXER_DGAIN)
        }
    };
    let memory_index = match bank {
        PhyRxGainBank::Wifi => index.to_u8(),
        PhyRxGainBank::Shared => index.to_u8().wrapping_add(0x50),
    };
    PhyGainMemoryEntry::generated_receive(
        oer_ip_espressif_fe_block::pbus_memory::TableMemoryIndex::new(memory_index),
        dc.codes(),
        index_dc.codes(),
        auxiliary.word(),
        encoded.get(),
        mixer_digital_gain,
        crate::analog::pbus::RX_PATH,
    )
}

/// Pure Rust replacement for complete ROM `phy_gen_rx_gain_table`, size 312,
/// for one bank, built when the crate is compiled.
///
/// The diagnostic argument of the ROM function only prints intermediate
/// values and is intentionally absent. The S31 cold parent uses fixed table
/// objects, so the bank stands for its five tables.
struct GeneratedRxGain<const SHARED: bool>;

impl<const SHARED: bool> GeneratedRxGain<SHARED> {
    const BANK: PhyRxGainBank = if SHARED {
        PhyRxGainBank::Shared
    } else {
        PhyRxGainBank::Wifi
    };

    const TABLE: PhyGeneratedRxGainTable = {
        // Every read of a table is an entry the generator's walk reaches;
        // a read past one refuses to build.
        macro_rules! at {
            ($table:expr, $index:expr) => {
                match entry(&$table, $index) {
                    Some(value) => value,
                    None => panic!("the generator walks inside its tables"),
                }
            };
        }
        macro_rules! of_bank {
            ($wifi:expr, $shared:expr, $index:expr) => {
                if SHARED {
                    at!($shared, $index)
                } else {
                    at!($wifi, $index)
                }
            };
        }
        let (maximum_gain, entry_count) = if SHARED {
            (0x12_u8, PHY_RX_GAIN_BASE_BANK_1.len())
        } else {
            (0x1c_u8, PHY_RX_GAIN_BASE_BANK_0.len())
        };
        let first_source = match PhyRxGainSource::of(Self::BANK, 0) {
            Some(source) => source,
            None => panic!("a bank has a first base gain"),
        };
        let mut words = [EncodedReceiveGain::UNSET; PHY_WIFI_RX_GAIN_GENERATED_CAPACITY];
        let mut sources = [first_source; PHY_WIFI_RX_GAIN_GENERATED_CAPACITY];
        let mut gain = of_bank!(
            PHY_RX_GAIN_THRESHOLD_BANK_0,
            PHY_RX_GAIN_THRESHOLD_BANK_1,
            0
        );
        let mut source_index = 0_usize;
        let mut output_index = 0_usize;
        // The output's places in turn, walked as slices: one a generated
        // gain, the walk ending at the last.
        let mut word_places: &mut [EncodedReceiveGain] = &mut words;
        let mut source_places: &mut [PhyRxGainSource] = &mut sources;
        loop {
            let advance = of_bank!(
                PHY_RX_GAIN_ADVANCE_BANK_0,
                PHY_RX_GAIN_ADVANCE_BANK_1,
                source_index
            );
            let threshold = of_bank!(
                PHY_RX_GAIN_THRESHOLD_BANK_0,
                PHY_RX_GAIN_THRESHOLD_BANK_1,
                source_index
            );
            if gain == threshold.wrapping_add_signed(advance) && source_index < entry_count - 1 {
                loop {
                    source_index += 1;
                    let next_advance = of_bank!(
                        PHY_RX_GAIN_ADVANCE_BANK_0,
                        PHY_RX_GAIN_ADVANCE_BANK_1,
                        source_index
                    );
                    if next_advance != 0 || source_index >= entry_count - 1 {
                        break;
                    }
                }
                gain = of_bank!(
                    PHY_RX_GAIN_THRESHOLD_BANK_0,
                    PHY_RX_GAIN_THRESHOLD_BANK_1,
                    source_index
                );
            }
            let base = of_bank!(
                PHY_RX_GAIN_BASE_BANK_0,
                PHY_RX_GAIN_BASE_BANK_1,
                source_index
            );
            let low = at!(PHY_RX_GAIN_LOW_FIELD, (gain / 6) as usize) & 0x0fff;
            let ([word, more_words @ ..], [source, more_sources @ ..]) =
                (word_places, source_places)
            else {
                panic!("the generated table holds every generated gain");
            };
            *word = base.encoded(low, gain % 6);
            *source = match PhyRxGainSource::of(Self::BANK, source_index) {
                Some(source) => source,
                None => panic!("the generator walks its bank's base gains"),
            };
            if maximum_gain < gain || output_index + 1 == PHY_WIFI_RX_GAIN_GENERATED_CAPACITY {
                break;
            }
            word_places = more_words;
            source_places = more_sources;
            output_index += 1;
            gain = gain.wrapping_add(1);
        }
        PhyGeneratedRxGainTable {
            words,
            sources,
            last: match PhyRxGainEntry::new(output_index) {
                Ok(last) => last,
                Err(_) => panic!("the generator stops inside the table"),
            },
        }
    };
}

/// The Wi-Fi bank's generated gain table, a constant of the build.
pub(crate) const WIFI_RX_GAIN_TABLE: PhyGeneratedRxGainTable = GeneratedRxGain::<false>::TABLE;
/// The shared bank's generated gain table, a constant of the build.
pub(crate) const SHARED_RX_GAIN_TABLE: PhyGeneratedRxGainTable = GeneratedRxGain::<true>::TABLE;

/// The two explicit `phy_param` bytes consumed by ROM `phy_reg_init`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRegisterInitParameters {
    /// `phy_param[0x121]`: the Wi-Fi table's.
    pub wifi: TableLimit,
    /// `phy_param[0x120]`: the shared table's.
    pub shared: TableLimit,
}

/// Explicit inputs captured before the Rust owner publishes the RX table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxTableInitParameters {
    pub wifi: TableLimit,
}

/// A position in the fixed-form RX table, its 79 entries.
pub(crate) type PhyRxTableEntry = Index<{ PHY_RX_TABLE_ENTRY_COUNT as usize }>;

/// Reproduce one of the 79 fixed-form `phy_rx_table_init` entries.
pub const fn phy_rx_table_gain_entry(index: PhyRxTableEntry) -> PhyGainMemoryEntry {
    PhyGainMemoryEntry::receive_table(
        oer_ip_espressif_fe_block::pbus_memory::TableMemoryIndex::new(index.to_u8()),
        crate::analog::pbus::RX_PATH,
    )
}

#[cfg(test)]
mod tests;
