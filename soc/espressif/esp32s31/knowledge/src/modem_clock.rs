//! S31 modem clock device order and module dependency sets.
//! SOURCE: ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK, ESP-IDF
//! `4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d`,
//! `components/esp_hw_support/modem/port/esp32s31/modem_clock_impl.c`;
//! `modem/include/modem/modem_clock_impl.h` and S31 `soc_caps.h`.
//! DATADUMP has no module dependency.

use oer_portable_values_bounded::{Set, bits::U32};

oer_portable_values_bounded::members! {
    /// Exact low-bit-first dependency identities, in the vendor device order.
    ///
    /// A member's place is its position in the vendor device order: a set's
    /// bit, never a register mask.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    #[repr(u8)]
    pub enum Dependency {
        /// Common front-end APB and ADC clocks.
        ModemAdcCommonFe,
        /// Private front-end clocks.
        ModemPrivateFe,
        /// The modem's clock from the PLL. The vendor acquires the 160 MHz reference around it; ours
        /// has it open from the bootstrap on.
        Pll160AndModemSource,
        /// Coexistence.
        Coexistence,
        /// The analog-I2C master's gate and its source.
        AnalogI2cMaster,
        /// Wi-Fi APB clock.
        WifiApb,
        /// Wi-Fi 44 MHz baseband clock.
        WifiBb44m,
        /// Wi-Fi MAC clock.
        WifiMac,
        /// Enabling pulses the Wi-Fi baseband reset before the clock.
        WifiBb,
        /// Shared Wi-Fi/Bluetooth 80x1 baseband clock.
        WifiBb80x1,
        /// Event Task Matrix clock.
        Etm,
        /// Bluetooth MAC clock.
        BtMac,
        /// Bluetooth security and timer clocks.
        BtPeripheral,
        /// Bluetooth and security APB clocks.
        BtApbAndSecurity,
        /// Shared Bluetooth/IEEE 802.15.4 baseband clock.
        BtIeee802154CommonBaseband,
        /// IEEE 802.15.4 APB and MAC clocks.
        Ieee802154ApbAndMac,
    }
}

oer_portable_values_bounded::members! {
    /// Radio modules that request modem clocks, with their vendor dependency sets.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum ModemClockModule {
        /// Analog I2C master module.
        AnalogI2cMaster,
        /// PHY module.
        Phy,
        /// Common front-end APB and ADC clocks.
        ModemAdcCommonFe,
        /// Coexistence.
        Coexistence,
        /// Wi-Fi module.
        Wifi,
        /// Bluetooth module.
        Bluetooth,
        /// PHY calibration module.
        PhyCalibration,
        /// IEEE 802.15.4 module.
        Ieee802154,
        /// Modem Event Task Matrix module.
        ModemEtm,
        /// Bluetooth APB module.
        BluetoothApb,
    }
}

impl ModemClockModule {
    /// The module's exact vendor dependency set.
    pub const fn dependencies(self) -> Set<Dependency> {
        use Dependency::{
            AnalogI2cMaster, BtApbAndSecurity, BtIeee802154CommonBaseband, BtMac, BtPeripheral,
            Coexistence, Etm, Ieee802154ApbAndMac, ModemAdcCommonFe, ModemPrivateFe,
            Pll160AndModemSource, WifiApb, WifiBb, WifiBb44m, WifiBb80x1, WifiMac,
        };
        match self {
            Self::AnalogI2cMaster => AnalogI2cMaster.set(),
            Self::Phy => ModemAdcCommonFe
                .set()
                .union(ModemPrivateFe.set())
                .union(Pll160AndModemSource.set())
                .union(WifiBb80x1.set())
                .union(AnalogI2cMaster.set()),
            Self::ModemAdcCommonFe => ModemAdcCommonFe.set().union(Pll160AndModemSource.set()),
            Self::Coexistence => Coexistence.set().union(Pll160AndModemSource.set()),
            Self::Wifi => WifiMac
                .set()
                .union(WifiApb.set())
                .union(WifiBb.set())
                .union(WifiBb44m.set())
                .union(Coexistence.set())
                .union(WifiBb80x1.set())
                .union(Pll160AndModemSource.set()),
            Self::Bluetooth => BtMac
                .set()
                .union(BtIeee802154CommonBaseband.set())
                .union(Etm.set())
                .union(Coexistence.set())
                .union(WifiBb80x1.set())
                .union(Pll160AndModemSource.set())
                .union(BtApbAndSecurity.set())
                .union(BtPeripheral.set()),
            Self::PhyCalibration => WifiApb
                .set()
                .union(WifiBb.set())
                .union(WifiBb44m.set())
                .union(WifiBb80x1.set())
                .union(Pll160AndModemSource.set())
                .union(BtIeee802154CommonBaseband.set())
                .union(BtApbAndSecurity.set()),
            Self::Ieee802154 => Ieee802154ApbAndMac
                .set()
                .union(BtIeee802154CommonBaseband.set())
                .union(Etm.set())
                .union(Coexistence.set())
                .union(WifiBb80x1.set())
                .union(Pll160AndModemSource.set())
                .union(BtApbAndSecurity.set()),
            Self::ModemEtm => Etm.set(),
            Self::BluetoothApb => BtApbAndSecurity
                .set()
                .union(Etm.set())
                .union(Pll160AndModemSource.set())
                .union(BtMac.set()),
        }
    }
}

/// The code of Bluetooth's low-power divider over the main crystal, in the twelve bits of
/// `MODEM_LPCON.LP_TIMER_CONF`: 40 MHz / (399 + 1) = 100 kHz.
///
/// SOURCE: ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK.
pub const BLUETOOTH_MAIN_XTAL_LOW_POWER_DIVIDER: U32<12> = U32::constant::<399>();
