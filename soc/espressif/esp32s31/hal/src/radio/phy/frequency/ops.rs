//! Frequency-memory and channel-switch operations over the generated PHY
//! frequency/channel block.

#![forbid(unsafe_code)]

use crate::layouts::{
    PhyFrequencyI2cCommandCommand, PhyFrequencyMemoryRecordCapAndSdm,
    PhyFrequencyMemoryRecordSdmHigh, PhyFrequencyMemoryRecordXtalDuty,
};
use crate::radio::phy::frequency::PhyChannelWidth;
use crate::radio::phy::registers::{FrequencyRegisters, PhyPlacement};
use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::U32;

/// Capture admission and the exact fields changed by ownership and read selection.
pub fn capture_read_configuration<P: PhyPlacement>(
    frequency: &FrequencyRegisters<P>,
) -> Option<super::ReadConfiguration> {
    let control = frequency.fe.read_frequency_control();
    let read = frequency.fe.read_frequency_memory_read_control();
    if control.channel_switch_pulse() || control.memory_write_pulse() || read.read_pulse() {
        return None;
    }
    Some(super::ReadConfiguration {
        control,
        number: frequency.fe.read_i2c_number_control(),
    })
}

/// Restore selection and ownership with fresh preserving RMWs; never pulse a writer.
pub fn restore_read_configuration<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    saved: super::ReadConfiguration,
) {
    frequency.fe.modify_i2c_number_control(|w| {
        w.set_memory_read_mode(saved.number.memory_read_mode());
    });
    frequency.fe.modify_frequency_control(|w| {
        w.set_memory_address_low(saved.control.memory_address_low())
            .assign_memory_address_high(saved.control.memory_address_high())
            .set_hardware_frequency_disable(saved.control.hardware_frequency_disable());
    });
}

// This lookup is evaluated only in the inline const below; both offsets and
// image geometry are generated from the register model, never a local address map.
const fn image_index(offsets: &[u32], offset: usize) -> usize {
    let mut index = 0;
    while index < offsets.len() {
        if offsets[index] as usize == offset {
            return index;
        }
        index += 1;
    }
    panic!("frequency word must belong to its owner's diagnostic image")
}

/// Ordered, side-effect-free whole-word observations from the generated image.
pub fn observe<P: PhyPlacement>(frequency: &FrequencyRegisters<P>) -> Option<super::Observation> {
    use oer_soc_espressif_esp32s31_pac::fe::{self, PhyFrequencyChannelOracleFe};
    let control_image = frequency.fe.radio_phy_register_image(
        const {
            image_index(
                &PhyFrequencyChannelOracleFe::<P::Fe>::RADIO_PHY_REGISTER_IMAGE_OFFSETS,
                fe::frequency_control::OFFSET,
            )
        },
    )?;
    let parameter_image = frequency.fe.radio_phy_register_image(
        const {
            image_index(
                &PhyFrequencyChannelOracleFe::<P::Fe>::RADIO_PHY_REGISTER_IMAGE_OFFSETS,
                fe::frequency_parameter_1_status::OFFSET,
            )
        },
    )?;
    let result = frequency.fe.read_frequency_memory_read_result().value();
    let control = frequency.fe.read_frequency_control();
    let ready = frequency
        .fe
        .read_frequency_parameter_1_status()
        .frequency_ready();
    Some(super::Observation {
        control_image,
        parameter_image,
        result,
        high_address_or_reset: control.memory_address_high(),
        ready,
    })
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
    /// Bind the complete recovered address sequence to its five-bit hardware
    /// domain.
    pub const fn new(values: [u8; 11]) -> Option<Self> {
        let mut bits = [U32::<5>::constant::<0>(); 11];
        let mut index = 0;
        while index != values.len() {
            match U32::new(values[index] as u32) {
                Ok(value) => bits[index] = value,
                Err(_) => return None,
            }
            index += 1;
        }
        Some(Self { values: bits })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ChannelCbwFields {
    pub(crate) tx_offset: U32<4>,
    pub(crate) control_0: U32<2>,
    pub(crate) control_1_high: U32<3>,
    pub(crate) control_1_low: U32<2>,
}

/// `phy_bb_bss_cbw40`'s primary-20 offset of `width`: 2 for the secondary
/// above, 1 below, 0 at 20 MHz. No meaning of the field's codes is
/// established beyond these images.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_bb_bss_cbw40`: code 2
/// gives 2, code 3 gives 1, any other 0); the codes of each width are
/// [`PhyChannelWidth`]'s.
pub(crate) const fn bss_tx_offset(width: PhyChannelWidth) -> U32<4> {
    match width {
        PhyChannelWidth::Mhz20 => U32::constant::<0>(),
        PhyChannelWidth::Mhz40SecondaryAbove => U32::constant::<2>(),
        PhyChannelWidth::Mhz40SecondaryBelow => U32::constant::<1>(),
    }
}

/// `phy_bb_cbw_chan_cfg`'s four field images of `width`, cited
/// configuration: no meaning of the fields' codes is established.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_bb_cbw_chan_cfg`, its
/// path for codes below 16: with `n` the code less two, saturating, the
/// offset and control 0 are `n`, control 1's high field is 1 for a nonzero
/// code and its low field 1 for a code of 2 or more). Its path for codes of
/// 16 and above and code 1 (the FPGA's 20 MHz) have no width here.
pub(crate) const fn channel_cbw_fields(width: PhyChannelWidth) -> ChannelCbwFields {
    match width {
        PhyChannelWidth::Mhz20 => ChannelCbwFields {
            tx_offset: U32::constant::<0>(),
            control_0: U32::constant::<0>(),
            control_1_high: U32::constant::<0>(),
            control_1_low: U32::constant::<0>(),
        },
        PhyChannelWidth::Mhz40SecondaryAbove => ChannelCbwFields {
            tx_offset: U32::constant::<0>(),
            control_0: U32::constant::<0>(),
            control_1_high: U32::constant::<1>(),
            control_1_low: U32::constant::<1>(),
        },
        PhyChannelWidth::Mhz40SecondaryBelow => ChannelCbwFields {
            tx_offset: U32::constant::<1>(),
            control_0: U32::constant::<1>(),
            control_1_high: U32::constant::<1>(),
            control_1_low: U32::constant::<1>(),
        },
    }
}

/// `phy_bb_bss_cbw40`'s filter selection of `width`: 0 at 20 MHz, 1 at 40.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_bb_bss_cbw40`: 0 for code
/// 0, 1 for any other).
const fn bss_filter_selection(width: PhyChannelWidth) -> U32<2> {
    match width {
        PhyChannelWidth::Mhz20 => U32::constant::<0>(),
        PhyChannelWidth::Mhz40SecondaryAbove | PhyChannelWidth::Mhz40SecondaryBelow => {
            U32::constant::<1>()
        }
    }
}

pub(crate) const fn rv32_signed_div(dividend: i32, divisor: i32) -> i32 {
    if divisor == 0 {
        -1
    } else if dividend == i32::MIN && divisor == -1 {
        i32::MIN
    } else {
        dividend / divisor
    }
}

/// Complete rev0 ROM `phy_nrx_freq_set`'s signed quotient, as its word:
/// the field's vendor cut keeps its low 24 bits.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL.
pub(crate) fn nrx_frequency_quotient(shift: u32, frequency: u32) -> u32 {
    let numerator = 0x50_u32.wrapping_mul(2_u32.wrapping_pow(shift % 32)) as i32;
    rv32_signed_div(numerator, frequency as i32) as u32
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
        Self(U32::affine::<STRIDE, BIAS, 256>(
            oer_portable_values_bounded::Index::from_byte(index),
        ))
    }

    /// The address as a number.
    pub const fn get(self) -> u16 {
        self.0.get() as u16
    }

    /// The address's low ten bits and its top bit, the register's two
    /// fields.
    const fn fields(self) -> (U32<10>, bool) {
        let (low, high) = self.0.split::<10, 1>();
        (low, high.get() != 0)
    }
}

/// The read mode of `phy_read_rf_freq_mem`.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL.
pub(crate) const RF_MEMORY_READ_MODE: U32<2> = U32::constant::<2>();

/// The read mode the P-FREQ diagnostic sheet held for its reads.
///
/// SOURCE: HW19_S31_FREQUENCY_SELECTION_20261027.
const DIAGNOSTIC_MEMORY_READ_MODE: U32<2> = U32::constant::<0>();

/// Select the recovered two-bit baseband mode.
pub fn set_baseband_mode<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    mode: crate::types::BasebandMode,
) {
    frequency.fe.modify_frequency_parameter_1_status(|w| {
        w.set_baseband_mode(mode);
    });
}

/// Apply `phy_freq_module_resetn`'s bit18 low/high writes with two fresh RMWs.
/// The electrical reset target and effective edge remain unqualified.
pub fn reset_module<P: PhyPlacement>(frequency: &mut FrequencyRegisters<P>) {
    // SOURCE: BX10_S31_FE_FREQ_RESET_CONTEXT_20261027.
    frequency.fe.modify_frequency_control(|w| {
        w.clear_memory_address_high();
    });
    // SOURCE: BX10_S31_FE_FREQ_RESET_CONTEXT_20261027.
    frequency.fe.modify_frequency_control(|w| {
        w.set_memory_address_high();
    });
}

/// Read the frequency memory's number word once the baseband's mode has settled.
pub fn observe_software_frequency_boundary<P: PhyPlacement>(frequency: &FrequencyRegisters<P>) {
    // REDUNDANT: a read whose value nothing takes. The vendor's
    // `phy_dis_hw_set_freq_new` drops it too (Blobray `function-records`, pin
    // `esp32s31/libphy`). Whether the read makes the mode's write arrive before what
    // follows is not known, and so it stays.
    let _ = frequency.fe.read_i2c_number_control();
}

/// Select whether hardware owns frequency updates.
pub fn set_hardware_control<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    control: crate::types::PhyFrequencyControl,
) {
    frequency.fe.modify_frequency_control(|w| {
        w.set_hardware_frequency_disable(control);
    });
}

/// Complete rev0 ROM `phy_freq_reg_init`'s default register mode: the
/// mode of its parameter override (0x20) is selected by a `phy_param` byte
/// this chip's PHY never sets.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL.
const REGISTER_MODE_DEFAULT: u8 = 0x42;

/// Apply complete rev0 ROM `phy_freq_reg_init(2, 4)`.
pub fn initialize_registers<P: PhyPlacement>(frequency: &mut FrequencyRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.fe.modify_frequency_control(|w| {
        w.clear_channel_switch_pulse()
            .set_hardware_frequency_disable(crate::types::PhyFrequencyControl::Hardware);
    });
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.fe.modify_frequency_control(|w| {
        w.set_bit_30_opaque();
    });
    frequency.fe.modify_frequency_control(|w| {
        w.set_bits_22_29_opaque(REGISTER_MODE_DEFAULT);
    });
    // The two vendor initialization images write undeclared bits; they stay
    // whole-word PAC operations.
    frequency.fe.frequency_parameter_0();
    frequency.fe.frequency_parameter_1_initialization();
}

/// Apply complete rev0 ROM `phy_freq_i2c_mem_write`.
pub fn write_memory<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    address: FrequencyMemoryAddress,
    payload: FrequencyMemoryPayload,
    mode: u8,
) {
    frequency.fe.modify_frequency_control(|w| {
        let (low, high) = address.fields();
        w.set_memory_address_low(low)
            .assign_memory_address_high(high);
    });
    frequency.fe.write_frequency_memory_data(|w| {
        match payload {
            FrequencyMemoryPayload::CapAndSdm(word) => w.set_data_cap_and_sdm(word),
            FrequencyMemoryPayload::SdmHigh(word) => w.set_data_sdm_high(word),
            FrequencyMemoryPayload::XtalDuty(word) => w.set_data_xtal_duty(word),
            FrequencyMemoryPayload::I2cCommand(word) => w.set_data_command(word),
        }
        .set_mode(mode);
    });
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.fe.modify_frequency_control(|w| {
        w.set_memory_write_pulse();
    });
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.fe.modify_frequency_control(|w| {
        w.clear_memory_write_pulse();
    });
}

/// Apply complete rev0 ROM `phy_read_rf_freq_mem`: the read word as the
/// record's capacitor and SDM low word, the one its caller reads back.
pub fn read_memory<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    address: FrequencyMemoryAddress,
) -> PhyFrequencyMemoryRecordCapAndSdm {
    frequency.fe.modify_frequency_control(|w| {
        let (low, high) = address.fields();
        w.set_memory_address_low(low)
            .assign_memory_address_high(high);
    });
    frequency.fe.modify_i2c_number_control(|w| {
        w.set_memory_read_mode(RF_MEMORY_READ_MODE);
    });
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.fe.modify_frequency_memory_read_control(|w| {
        w.set_read_pulse();
    });
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.fe.modify_frequency_memory_read_control(|w| {
        w.clear_read_pulse();
    });
    frequency
        .fe
        .read_frequency_memory_read_result()
        .value_cap_and_sdm()
}

/// The held mode-0 read used by the P-FREQ diagnostic sheet.
///
/// SOURCE: HW19_S31_FREQUENCY_SELECTION_20261027. This preserves that
/// experiment's selection and read pulse; its empirical reference does not
/// establish the returned word's decoding or a memory-bank geometry.
pub fn read_memory_mode0<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    address: FrequencyMemoryAddress,
) -> u32 {
    frequency.fe.modify_frequency_control(|w| {
        let (low, high) = address.fields();
        w.set_memory_address_low(low)
            .assign_memory_address_high(high);
    });
    frequency.fe.modify_i2c_number_control(|w| {
        w.set_memory_read_mode(DIAGNOSTIC_MEMORY_READ_MODE);
    });
    frequency.fe.modify_frequency_memory_read_control(|w| {
        w.set_read_pulse();
    });
    frequency.fe.modify_frequency_memory_read_control(|w| {
        w.clear_read_pulse();
    });
    frequency.fe.read_frequency_memory_read_result().value()
}

/// Restore the low frequency-control channel index without pulsing a switch:
/// the entry of the frequency memory a switch selects, the field's whole
/// byte.
pub fn set_channel_index<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    index: oer_portable_values_bounded::Index<256>,
) {
    frequency.fe.modify_frequency_control(|w| {
        w.set_channel_index(index.to_u8());
    });
}

/// `phy_freq_i2c_num_addr`'s writes: the two prefix addresses in one
/// fresh-read RMW of `I2C_NUMBER_CONTROL`, then the three address words in
/// ascending order, each written whole.
pub fn configure_i2c_number_addresses<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    addresses: PhyFrequencyI2cNumberAddresses,
) {
    let [a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10] = addresses.values;
    let zero = U32::<5>::constant::<0>();
    frequency.fe.modify_i2c_number_control(|w| {
        w.set_bits_8_12_opaque(a0).set_bits_13_17_opaque(a1);
    });
    write_i2c_number_word(frequency, Index::constant::<0>(), [a2, a3, a4, a5, a6, a7]);
    write_i2c_number_word(
        frequency,
        Index::constant::<1>(),
        [a8, a9, a10, zero, zero, zero],
    );
    write_i2c_number_word(frequency, Index::constant::<2>(), [zero; 6]);
}

/// Store one address word whole: six five-bit addresses, zero above them.
fn write_i2c_number_word<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    index: Index<3>,
    [f0, f1, f2, f3, f4, f5]: [U32<5>; 6],
) {
    frequency.fe.write_i2c_number_word(index, |w| {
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
pub fn start_channel_switch<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    index: oer_portable_values_bounded::Index<256>,
) {
    set_channel_index(frequency, index);
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.fe.modify_frequency_control(|w| {
        w.set_channel_switch_pulse();
    });
}

/// Complete the caller-delayed clear of `phy_freq_chan_en_sw`.
pub fn clear_channel_switch<P: PhyPlacement>(frequency: &mut FrequencyRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.fe.modify_frequency_control(|w| {
        w.clear_channel_switch_pulse();
    });
}

/// Sample the frequency-ready field exactly once.
pub fn frequency_ready<P: PhyPlacement>(frequency: &FrequencyRegisters<P>) -> bool {
    frequency
        .fe
        .read_frequency_parameter_1_status()
        .frequency_ready()
}

/// Apply complete rev0 ROM `phy_nrx_freq_set`.
pub fn configure_nrx_frequency<P: PhyPlacement>(
    frequency_registers: &mut FrequencyRegisters<P>,
    frequency: u32,
) {
    configure_nrx_frequency_between_samples(frequency_registers, frequency, |_| {});
}

/// [`configure_nrx_frequency`] with `between` run once between the ROM's two
/// samples of the word, where a test changes the word to tell them apart.
///
/// The ROM samples the word twice: the first sample supplies the eight-bit
/// shift selector, the second the high fields its single store keeps. The
/// second sample is the read of the field update.
pub(crate) fn configure_nrx_frequency_between_samples<P: PhyPlacement>(
    frequency_registers: &mut FrequencyRegisters<P>,
    frequency: u32,
    between: impl FnOnce(&mut FrequencyRegisters<P>),
) {
    let first = frequency_registers.wifi_bb.read_nrx_frequency_control();
    let shift = first.frequency_numerator_shift().get() + first.bits_29_31_opaque().get() * 0x20;
    between(frequency_registers);
    let quotient = nrx_frequency_quotient(shift, frequency);
    frequency_registers
        .wifi_bb
        .modify_nrx_frequency_control(|w| {
            w.set_nrx_quotient_low_bits(quotient);
        });
}

/// Apply the two NRX writes inside complete rev0 ROM `phy_bb_reg_init`.
pub fn initialize_nrx_baseband<P: PhyPlacement>(frequency: &mut FrequencyRegisters<P>) {
    // The complete ROM body replaces the twenty-four-bit multifunction field
    // with this bounded initialization image.
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.wifi_bb.modify_nrx_frequency_control(|w| {
        w.set_bits_0_23_opaque(U32::constant::<0x433af>());
    });
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.wifi_bb.modify_nrx_frequency_control(|w| {
        w.set_frequency_numerator_shift(U32::constant::<0x17>());
    });
}

/// Publish the channel-offset prefix of complete `phy_bb_bss_cbw40`.
pub fn configure_bss_cbw_prefix<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    width: PhyChannelWidth,
) {
    let offset = bss_tx_offset(width);
    frequency.wifi_mac.modify_channel_tx_offset_control(|w| {
        w.set_primary_20_channel_offset(offset);
    });
}

/// Publish the three FBW suffix edges of complete `phy_bb_bss_cbw40`.
pub fn configure_bss_cbw_suffix<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    width: PhyChannelWidth,
) {
    let selection = bss_filter_selection(width);
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.fe.modify_fbw_bt_filter_control(|w| {
        w.clear_bit_16_opaque().clear_bit_19_opaque();
    });
    frequency.fe.modify_fbw_bt_filter_control(|w| {
        w.set_bits_17_18_opaque(selection);
    });
    frequency.fe.modify_fbw_bt_filter_control(|w| {
        w.set_bits_20_21_opaque(selection);
    });
}

/// Apply the four fresh-read replacements of complete `phy_bb_cbw_chan_cfg`.
pub fn configure_channel_cbw<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    width: PhyChannelWidth,
) {
    let fields = channel_cbw_fields(width);
    let ChannelCbwFields {
        control_0,
        control_1_high,
        control_1_low,
        ..
    } = fields;
    write_channel_tx_offset(&mut frequency.wifi_mac, width);
    frequency.wifi_bb.modify_channel_cbw_control_0(|w| {
        w.set_bits_0_1_opaque(control_0);
    });
    frequency.wifi_bb.modify_channel_cbw_control_1(|w| {
        w.set_bits_2_4_opaque(control_1_high);
    });
    frequency.wifi_bb.modify_channel_cbw_control_1(|w| {
        w.set_bits_0_1_opaque(control_1_low);
    });
}

/// The first of [`configure_channel_cbw`]'s writes alone: the channel's
/// offset nibble of `CHANNEL_TX_OFFSET_CONTROL`, inside the `WIFI_MAC`
/// block, from `channel_cbw_fields(width).tx_offset`. The radio domain writes
/// it back after the MAC's block reset, which clears it; the baseband's
/// words are outside that block.
pub(crate) fn write_channel_tx_offset<P: oer_portable_machine_mmio::Placement>(
    wifi_mac: &mut oer_ip_espressif_wifi_mac_block::registers::ChannelOffset<P>,
    width: PhyChannelWidth,
) {
    let tx_offset = channel_cbw_fields(width).tx_offset;
    // Channel offset owns only the low nibble. Preserve the adjacent
    // minimum-power setting, as both ROM channel setters do.
    wifi_mac.modify_channel_tx_offset_control(|w| {
        w.set_primary_20_channel_offset(tx_offset);
    });
}

/// Apply the three fresh-read updates of complete `phy_bt_filter_reg`.
pub fn configure_bt_filter<P: PhyPlacement>(frequency: &mut FrequencyRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.fe.modify_fbw_bt_filter_control(|w| {
        w.set_bit_25_opaque();
    });
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.fe.modify_fbw_bt_filter_control(|w| {
        w.clear_bit_22_opaque();
    });
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.fe.modify_fbw_bt_filter_control(|w| {
        w.set_bits_23_24_opaque(U32::constant::<0x0>());
    });
}

/// Publish the TX-cap readback into command-memory entry one.
///
/// SOURCE: ROM_REV0_PHY_I2C. ROM `phy_i2c_master_mem_txcap` stores TXRF
/// register 2 with the readback in command slot one.
pub(crate) fn publish_tx_cap<P: Placement, R: Placement>(
    bus: &mut oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<P, R>,
    value: u8,
) {
    bus.write_command_slot(
        Index::constant::<1>(),
        oer_soc_espressif_esp32s31_pac::analog_i2c::Address::new(
            oer_soc_espressif_esp32s31_pac::analog_i2c::blocks::TXRF.code(),
            2,
        ),
        value,
    );
}

#[cfg(test)]
mod tests;
