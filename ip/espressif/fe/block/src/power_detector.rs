//! The power detector and its converter, which measure the tone that the transmitter sends.
//!
//! The wait of a conversion and the circuit's mode, which is another block's word, are the caller's.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

use crate::registers::{Baseband, power_detector_table_1};

/// What the power detector's converter read, or the mean of several readings.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct SarCode(u16);

impl SarCode {
    /// The code `code`.
    pub const fn new(code: u16) -> Self {
        Self(code)
    }

    /// The code.
    pub const fn get(self) -> u16 {
        self.0
    }
}

/// The two fields that a calibration of the transmitter's DC offset sets, as read. No meaning of
/// either is established.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxDcPowerDetector {
    /// Bits 7 to 0 of the detector's second table word.
    pub table: u8,
    /// Bits 11 to 4 of its control.
    pub calibration: u8,
}

/// The word of the power detector's reference. No meaning of its bits is established.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DetectorReference(u16);

impl DetectorReference {
    /// The reference `word`.
    pub const fn new(word: u16) -> Self {
        Self(word)
    }
}

/// The power detector's table byte (`POWER_DETECTOR_TABLE_1` bits 7:0)
/// as the registration leaves it: the low byte of the word `0x00ff0f64`, which
/// [`Baseband::initialize_power_detector_registers`] stores and nothing but the TX DC
/// calibration's level writes after it.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR (`phy_pwdet_reg_init`),
/// BLOB_BX16_ROM_PWDET_IMAGE_20261027;
/// BLOB_LIBPHY_CALIBRATION_LEVEL_FIELDS_20261214: the field's only writers
/// are `phy_pwdet_reg_init` and `phy_txdc_cal_pwdet_init`.
pub const POWER_DETECTOR_REGISTRATION_TABLE: u8 = 0x64;

/// The other bits of that word, whose meaning is unknown.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR, BLOB_BX16_ROM_PWDET_IMAGE_20261027.
const POWER_DETECTOR_REGISTRATION_TABLE_1_HIGH: U32<24> = U32::constant::<0xff0f>();

/// The word before it, whose meaning is unknown.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR (`phy_pwdet_reg_init`).
const POWER_DETECTOR_REGISTRATION_TABLE_0: u32 = 0x0f0f_0fff;

/// The power detector's calibration field (`POWER_DETECTOR_CONTROL` bits
/// 11:4) as the registration leaves it.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR (`phy_pwdet_reg_init` writes
/// 0x50), the same Blobray reading as [`POWER_DETECTOR_REGISTRATION_TABLE`].
pub const POWER_DETECTOR_REGISTRATION_CALIBRATION: u8 = 0x50;

/// Complete ROM `phy_pwdet_reg_init`'s power-detector reference.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR.
const POWER_DETECTOR_INITIAL_REFERENCE: DetectorReference = DetectorReference::new(0xaaaa);

/// Complete ROM `phy_en_pwdet`'s power-detector reference.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR.
const POWER_DETECTOR_ENABLED_REFERENCE: DetectorReference = DetectorReference::new(0x016a);

impl<P: Placement> Baseband<P> {
    /// Apply the five internal-MMIO stores of complete ROM `phy_pwdet_reg_init`.
    pub fn initialize_power_detector_registers(&mut self) {
        self.write_word_0810_opaque(|w| {
            w.set_bits_0_31_opaque(POWER_DETECTOR_REGISTRATION_TABLE_0);
        });
        self.store_power_detector_table_1(power_detector_table_1::Whole {
            bits_0_7_opaque: POWER_DETECTOR_REGISTRATION_TABLE,
            bits_8_31_opaque: POWER_DETECTOR_REGISTRATION_TABLE_1_HIGH,
        });
        self.modify_power_detector_control(|w| {
            w.set_bits_4_11_opaque(POWER_DETECTOR_REGISTRATION_CALIBRATION);
        });
        self.set_power_detector_reference(POWER_DETECTOR_INITIAL_REFERENCE);
        // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
        self.modify_power_detector_control(|w| {
            w.set_bits_20_22_opaque(U32::constant::<0x2>());
        });
    }

    /// Apply the internal-MMIO portion of complete ROM `phy_en_pwdet`.
    pub fn configure_power_detector_enabled(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
        self.modify_power_detector_control(|w| {
            w.clear_bit_2_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
        self.modify_power_detector_control(|w| {
            w.clear_bit_1_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
        self.modify_power_detector_control(|w| {
            w.clear_bit_3_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
        self.modify_power_detector_sar_control_status(|w| {
            w.set_bits_12_13_opaque(U32::constant::<0x3>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
        self.modify_power_detector_sar_control_status(|w| {
            w.clear_bit_9_opaque();
        });
        self.set_power_detector_reference(POWER_DETECTOR_ENABLED_REFERENCE);
    }

    /// Set the final background-control bit after PWDET enable.
    pub fn enable_power_detector_background_control(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
        self.modify_power_detector_control(|w| {
            w.set_bit_16_opaque();
        });
    }

    /// Publish the two temporary TX-DC PWDET calibration fields.
    pub fn apply_txdc_power_detector_calibration(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
        self.modify_power_detector_table_1(|w| {
            w.set_bits_0_7_opaque(0xf0);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
        self.modify_power_detector_control(|w| {
            w.set_bits_4_11_opaque(0x78);
        });
    }

    /// Select TX-DC SAR mode one after the initial PBus setup.
    pub fn configure_txdc_power_detector_sar(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
        self.modify_power_detector_sar_control_status(|w| {
            w.set_bits_12_13_opaque(U32::constant::<0x1>());
        });
    }

    /// Write the two TX-DC PWDET fields back to the registration's values
    /// ([`POWER_DETECTOR_REGISTRATION_TABLE`],
    /// [`POWER_DETECTOR_REGISTRATION_CALIBRATION`]) and select the final SAR
    /// mode: the TX DC calibration level's take-down. Known values: nothing is
    /// read first.
    pub fn restore_txdc_power_detector(&mut self) {
        self.modify_power_detector_table_1(|w| {
            w.set_bits_0_7_opaque(POWER_DETECTOR_REGISTRATION_TABLE);
        });
        self.modify_power_detector_control(|w| {
            w.set_bits_4_11_opaque(POWER_DETECTOR_REGISTRATION_CALIBRATION);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
        self.modify_power_detector_sar_control_status(|w| {
            w.set_bits_12_13_opaque(U32::constant::<0x3>());
        });
    }

    /// Publish one zero-extended power-detector reference word.
    pub fn set_power_detector_reference(&mut self, reference: DetectorReference) {
        self.write_power_detector_reference(|w| {
            w.set_reference_code(reference.0);
        });
    }

    /// Pulse the power-detector SAR trigger through two fresh RMW edges.
    pub fn trigger_power_detector_sar(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
        self.modify_power_detector_control(|w| {
            w.clear_sar_trigger();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
        self.modify_power_detector_control(|w| {
            w.set_sar_trigger();
        });
    }

    /// Read the SVD-described power-detector readiness field.
    pub fn power_detector_ready(&self) -> bool {
        self.read_power_detector_sar_control_status().sar_ready() == U32::constant::<0b111>()
    }

    /// Read the SVD-described power-detector SAR sample field: the first
    /// result word's upper sample, then the three result words after it, as
    /// rev0 ROM `phy_read_sar_dout` reads all four.
    pub fn power_detector_sar_sample(&self) -> SarCode {
        let [low, high, _, _] = self
            .read_power_detector_sar_result()
            .sar_sample()
            .get()
            .to_le_bytes();
        // REDUNDANT: the reads of the three result words after the first. Rev0
        // ROM `phy_read_sar_dout` (+0x10, a loop over FE +0x81c..+0x82c) reads
        // all four and stores their eight samples; its caller
        // `phy_get_tone_sar_dout_` (+0x32) consumes only the first word's upper
        // sample (Blobray `function-records`; ROM_REV0_PHY_SAR_LANE_CONSUMERS).
        // A build without them (HW_S31_REGISTRATION_MARKS_20261218) registered
        // done, and its 109 words and 63 analog registers at channel 13 lay
        // within the three runs' spread. Not known: whether reading a result
        // word clears or shifts anything (no read-clear or retention semantics
        // is recorded), other boards and temperatures, and how a pass after the
        // registration reads; so the reads stay.
        let _ = self.read_power_detector_sar_result_1();
        let _ = self.read_power_detector_sar_result_2();
        let _ = self.read_power_detector_sar_result_3();
        SarCode(u16::from_le_bytes([low, high]))
    }

    /// The two fields that a calibration of the transmitter's DC offset sets, the table's byte and
    /// the calibration's: two reads, no write.
    pub fn observe_txdc_power_detector(&self) -> TxDcPowerDetector {
        TxDcPowerDetector {
            table: self.read_power_detector_table_1().bits_0_7_opaque(),
            calibration: self.read_power_detector_control().bits_4_11_opaque(),
        }
    }
}
