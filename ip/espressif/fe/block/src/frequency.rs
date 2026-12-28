//! The channel's frequency: the memory of the synthesizer's records, the switch to one of them, the
//! owner of its updates and the filters' bandwidth.
//!
//! The table of the records and the waits about a switch are the caller's.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use crate::registers::{
    Frequency,
    frequency_control::{self, HardwareFrequencyDisable},
    frequency_parameter_1_status::BasebandMode,
    layouts::{
        PhyFrequencyI2cCommandCommand, PhyFrequencyMemoryRecordCapAndSdm,
        PhyFrequencyMemoryRecordSdmHigh, PhyFrequencyMemoryRecordXtalDuty,
    },
};

/// Ordered observations; READY is the only sourced completion indication here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation {
    pub control: frequency_control::R,
    /// The whole word, for a diagnostic record.
    pub parameter_image: u32,
    pub result: u32,
    pub ready: bool,
}

/// The payload of one frequency-memory write: one of the words
/// `FREQUENCY_MEMORY_DATA.DATA` carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrequencyMemoryPayload {
    /// A record's capacitor and SDM low word.
    CapAndSdm(PhyFrequencyMemoryRecordCapAndSdm),
    /// A record's SDM high word.
    SdmHigh(PhyFrequencyMemoryRecordSdmHigh),
    /// A record's crystal-duty word.
    XtalDuty(PhyFrequencyMemoryRecordXtalDuty),
    /// A frequency-I2C command.
    I2cCommand(PhyFrequencyI2cCommandCommand),
}

/// The mode written with a word of the memory. No meaning of its codes is established beyond the
/// words that the vendor writes with each.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_freq_i2c_mem_write`'s callers).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemoryWriteMode {
    /// 7: a word whose third byte the writer means, a record's or a command's with its data.
    ThreeBytes,
    /// 3: a word whose third byte the writer leaves zero, a command without data and the record's
    /// corrected capacitor.
    TwoBytes,
}

impl MemoryWriteMode {
    const fn code(self) -> u8 {
        match self {
            Self::ThreeBytes => 7,
            Self::TwoBytes => 3,
        }
    }
}

/// Semantic PHY-I2C number-address sequence consumed by
/// `phy_freq_i2c_num_addr`.
///
/// Callers provide only the eleven addresses recovered from the vendor
/// descriptor graph.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyI2cNumberAddresses {
    values: [U32<5>; 11],
}

impl PhyFrequencyI2cNumberAddresses {
    /// The complete recovered address sequence.
    pub const fn new(values: [U32<5>; 11]) -> Self {
        Self { values }
    }
}

/// One address of frequency memory: eleven bits, of which the low ten and
/// the top one go to separate fields.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrequencyMemoryAddress(U32<11>);

impl FrequencyMemoryAddress {
    /// The last address of the domain.
    pub const LAST: u16 = 0x7ff;

    /// The address `value`, when the memory has it.
    pub const fn new(value: u16) -> Option<Self> {
        match U32::new(value as u32) {
            Ok(address) => Some(Self(address)),
            Err(_) => None,
        }
    }

    /// `index * STRIDE + BIAS`, the form of every address the tables
    /// compute (a table's base is part of its bias). The field holds the
    /// largest value, checked where it is monomorphized, so no run-time
    /// value can leave the memory.
    pub const fn scaled<const STRIDE: u32, const BIAS: u32>(index: u8) -> Self {
        Self(U32::affine::<STRIDE, BIAS, 256>(Index::from_byte(index)))
    }

    /// The address as a number.
    pub const fn get(self) -> u16 {
        self.0.to_u16()
    }

    /// The address's low ten bits and its top bit, the register's two
    /// fields.
    const fn fields(self) -> (U32<10>, bool) {
        let (low, high) = self.0.split::<10, 1>();
        (low, high.get() != 0)
    }
}

/// The bandwidth of the front end's filters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilterBandwidth {
    Mhz20,
    Mhz40,
}

/// The read mode of `phy_read_rf_freq_mem`.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL.
const RF_MEMORY_READ_MODE: U32<2> = U32::constant::<2>();

/// Complete rev0 ROM `phy_freq_reg_init`'s default register mode: the
/// mode of its parameter override (0x20) is selected by a `phy_param` byte
/// this chip's PHY never sets.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL.
const REGISTER_MODE_DEFAULT: u8 = 0x42;

impl<P: Placement> Frequency<P> {
    /// The control, the parameter with its ready bit and the read's result, in this order.
    pub fn observe(&self) -> Observation {
        let control = self.read_frequency_control();
        let parameter_image = self.read_frequency_parameter_1_status().record_word();
        let result = self.read_frequency_memory_read_result().value();
        let ready = self.read_frequency_parameter_1_status().frequency_ready();
        Observation {
            control,
            parameter_image,
            result,
            ready,
        }
    }

    /// Select the recovered two-bit baseband mode.
    pub fn set_baseband_mode(&mut self, mode: BasebandMode) {
        self.modify_frequency_parameter_1_status(|w| {
            w.set_baseband_mode(mode);
        });
    }

    /// Apply `phy_freq_module_resetn`'s bit18 low/high writes with two fresh RMWs.
    /// The electrical reset target and effective edge remain unqualified.
    pub fn reset_module(&mut self) {
        // SOURCE(esp32s31): BX10_S31_FE_FREQ_RESET_CONTEXT_20261027.
        self.modify_frequency_control(|w| {
            w.clear_memory_address_high();
        });
        // SOURCE(esp32s31): BX10_S31_FE_FREQ_RESET_CONTEXT_20261027.
        self.modify_frequency_control(|w| {
            w.set_memory_address_high();
        });
    }

    /// Read the frequency memory's number word once the baseband's mode has settled.
    pub fn observe_software_frequency_boundary(&self) {
        // REDUNDANT: a read whose value nothing takes. The vendor's
        // `phy_dis_hw_set_freq_new` drops it too (Blobray `function-records`, pin
        // `esp32s31/libphy`). Whether the read makes the mode's write arrive before what
        // follows is not known, and so it stays.
        let _ = self.read_i2c_number_control();
    }

    /// Select whether hardware owns frequency updates.
    pub fn set_hardware_control(&mut self, control: HardwareFrequencyDisable) {
        self.modify_frequency_control(|w| {
            w.set_hardware_frequency_disable(control);
        });
    }

    /// Apply complete rev0 ROM `phy_freq_reg_init(2, 4)`.
    pub fn initialize_registers(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
        self.modify_frequency_control(|w| {
            w.clear_channel_switch_pulse()
                .set_hardware_frequency_disable(HardwareFrequencyDisable::Hardware);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
        self.modify_frequency_control(|w| {
            w.set_bit_30_opaque();
        });
        self.modify_frequency_control(|w| {
            w.set_bits_22_29_opaque(REGISTER_MODE_DEFAULT);
        });
        // The two vendor initialization images write undeclared bits; they are
        // the unit's fixed stores.
        self.initialize_frequency_parameters_word_0024_opaque();
        self.initialize_frequency_parameters_frequency_parameter_1_status();
    }

    /// Apply complete rev0 ROM `phy_freq_i2c_mem_write`.
    pub fn write_memory(
        &mut self,
        address: FrequencyMemoryAddress,
        payload: FrequencyMemoryPayload,
        mode: MemoryWriteMode,
    ) {
        self.modify_frequency_control(|w| {
            let (low, high) = address.fields();
            w.set_memory_address_low(low)
                .assign_memory_address_high(high);
        });
        self.write_frequency_memory_data(|w| {
            match payload {
                FrequencyMemoryPayload::CapAndSdm(word) => w.set_data_cap_and_sdm(word),
                FrequencyMemoryPayload::SdmHigh(word) => w.set_data_sdm_high(word),
                FrequencyMemoryPayload::XtalDuty(word) => w.set_data_xtal_duty(word),
                FrequencyMemoryPayload::I2cCommand(word) => w.set_data_command(word),
            }
            .set_mode(mode.code());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
        self.modify_frequency_control(|w| {
            w.set_memory_write_pulse();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
        self.modify_frequency_control(|w| {
            w.clear_memory_write_pulse();
        });
    }

    /// Apply complete rev0 ROM `phy_read_rf_freq_mem`: the read word as the
    /// record's capacitor and SDM low word, the one its caller reads back.
    pub fn read_memory(
        &mut self,
        address: FrequencyMemoryAddress,
    ) -> PhyFrequencyMemoryRecordCapAndSdm {
        self.modify_frequency_control(|w| {
            let (low, high) = address.fields();
            w.set_memory_address_low(low)
                .assign_memory_address_high(high);
        });
        self.modify_i2c_number_control(|w| {
            w.set_memory_read_mode(RF_MEMORY_READ_MODE);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
        self.modify_frequency_memory_read_control(|w| {
            w.set_read_pulse();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
        self.modify_frequency_memory_read_control(|w| {
            w.clear_read_pulse();
        });
        self.read_frequency_memory_read_result().value_cap_and_sdm()
    }

    /// Restore the low frequency-control channel index without pulsing a switch:
    /// the entry of the frequency memory a switch selects, the field's whole
    /// byte.
    pub fn set_channel_index(&mut self, index: Index<256>) {
        self.modify_frequency_control(|w| {
            w.set_channel_index(index.to_u8());
        });
    }

    /// `phy_freq_i2c_num_addr`'s writes: the two prefix addresses in one
    /// fresh-read RMW of `I2C_NUMBER_CONTROL`, then the three address words in
    /// ascending order, each written whole.
    pub fn configure_i2c_number_addresses(&mut self, addresses: PhyFrequencyI2cNumberAddresses) {
        let [a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10] = addresses.values;
        let zero = U32::<5>::constant::<0>();
        self.modify_i2c_number_control(|w| {
            w.set_bits_8_12_opaque(a0).set_bits_13_17_opaque(a1);
        });
        self.store_number_addresses(Index::constant::<0>(), [a2, a3, a4, a5, a6, a7]);
        self.store_number_addresses(Index::constant::<1>(), [a8, a9, a10, zero, zero, zero]);
        self.store_number_addresses(Index::constant::<2>(), [zero; 6]);
    }

    /// Store one address word whole: six five-bit addresses, zero above them.
    fn store_number_addresses(&mut self, index: Index<3>, [f0, f1, f2, f3, f4, f5]: [U32<5>; 6]) {
        self.write_i2c_number_word(index, |w| {
            w.set_bits_0_4_opaque(f0)
                .set_bits_5_9_opaque(f1)
                .set_bits_10_14_opaque(f2)
                .set_bits_15_19_opaque(f3)
                .set_bits_20_24_opaque(f4)
                .set_bits_25_29_opaque(f5)
                .set_bits_30_31_opaque(U32::constant::<0>());
        });
    }

    /// Publish the two pre-delay edges of `phy_freq_chan_en_sw`.
    pub fn start_channel_switch(&mut self, index: Index<256>) {
        self.set_channel_index(index);
        // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
        self.modify_frequency_control(|w| {
            w.set_channel_switch_pulse();
        });
    }

    /// Complete the caller-delayed clear of `phy_freq_chan_en_sw`.
    pub fn clear_channel_switch(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
        self.modify_frequency_control(|w| {
            w.clear_channel_switch_pulse();
        });
    }

    /// Sample the frequency-ready field exactly once.
    pub fn frequency_ready(&self) -> bool {
        self.read_frequency_parameter_1_status().frequency_ready()
    }

    /// Apply the three fresh-read updates of complete `phy_bt_filter_reg`.
    pub fn configure_bt_filter(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
        self.modify_fbw_bt_filter_control(|w| {
            w.set_bit_25_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
        self.modify_fbw_bt_filter_control(|w| {
            w.clear_bit_22_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
        self.modify_fbw_bt_filter_control(|w| {
            w.set_bits_23_24_opaque(U32::constant::<0x0>());
        });
    }

    /// The front end's three writes that end complete `phy_bb_bss_cbw40`: its filters' selection.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_bb_bss_cbw40`: 0 for code
    /// 0, 1 for any other).
    pub fn configure_bss_filter(&mut self, bandwidth: FilterBandwidth) {
        let selection: U32<2> = match bandwidth {
            FilterBandwidth::Mhz20 => U32::constant::<0>(),
            FilterBandwidth::Mhz40 => U32::constant::<1>(),
        };
        // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
        self.modify_fbw_bt_filter_control(|w| {
            w.clear_bit_16_opaque().clear_bit_19_opaque();
        });
        self.modify_fbw_bt_filter_control(|w| {
            w.set_bits_17_18_opaque(selection);
        });
        self.modify_fbw_bt_filter_control(|w| {
            w.set_bits_20_21_opaque(selection);
        });
    }
}
