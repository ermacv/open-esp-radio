//! The modem's Wi-Fi enable as a device model for the journal of register accesses: told of the
//! writes of its word, it answers its reads.

use core::cell::Cell;

use oer_portable_machine_model::{Read, Write, offset};
use oer_soc_espressif_esp32s31_pac::{
    instances,
    modem_syscon::{ModemSysconRadio, wifi_bb_cfg},
};

/// The words of the modem's system configuration a copy holds.
const MODEM_SYSCON_WORDS: usize = instances::modem_syscon::SIZE / 4;

/// The Wi-Fi baseband's enable: as the modem's owner left it before a run
/// (made up for a test: the owner's set-up is outside the PHY's runs), then
/// as a write of the word sets it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WifiBaseband {
    Enabled,
    Disabled,
}

/// The modem's enables, of which the PHY reads the Wi-Fi baseband's.
///
/// SOURCE: ROM_REV0_PHY_PBUS (`phy_pbus_force_mode` loads
/// `MODEM_SYSCON.WIFI_BB_CFG` and branches on `WIFI_ENABLE`).
#[derive(Debug)]
pub struct ModemEnables {
    wifi_baseband: Cell<WifiBaseband>,
}

impl ModemEnables {
    /// The enables with the Wi-Fi baseband's as its owner left it.
    pub const fn new(wifi_baseband: WifiBaseband) -> Self {
        Self {
            wifi_baseband: Cell::new(wifi_baseband),
        }
    }

    /// The Wi-Fi baseband's enable now.
    pub fn wifi_baseband(&self) -> WifiBaseband {
        self.wifi_baseband.get()
    }

    /// Told of `write`: a write of the configuration word sets the enable.
    pub fn written(&self, write: &Write) {
        if write.offset.get() / 4 != offset!(wifi_bb_cfg::OFFSET).get() / 4 {
            return;
        }
        let mut words = [0; MODEM_SYSCON_WORDS];
        let Some(word) = words.get_mut(wifi_bb_cfg::OFFSET / 4) else {
            return;
        };
        *word = write.word;
        let Ok(modem) = ModemSysconRadio::host(&mut words) else {
            return;
        };
        self.wifi_baseband
            .set(match modem.read_wifi_bb_cfg().wifi_enable() {
                wifi_bb_cfg::WifiEnable::Enabled => WifiBaseband::Enabled,
                wifi_bb_cfg::WifiEnable::Disabled => WifiBaseband::Disabled,
            });
    }

    /// The answer of `read` if it reads the configuration word: what was
    /// written, with the Wi-Fi baseband's enable as it stands.
    pub fn answer(&self, read: &Read) -> Option<u32> {
        if read.offset.get() / 4 != offset!(wifi_bb_cfg::OFFSET).get() / 4 {
            return None;
        }
        let mut words = [0; MODEM_SYSCON_WORDS];
        *words.get_mut(wifi_bb_cfg::OFFSET / 4)? = read.written();
        ModemSysconRadio::host(&mut words)
            .ok()?
            .modify_wifi_bb_cfg(|w| {
                w.set_wifi_enable(match self.wifi_baseband.get() {
                    WifiBaseband::Enabled => wifi_bb_cfg::WifiEnable::Enabled,
                    WifiBaseband::Disabled => wifi_bb_cfg::WifiEnable::Disabled,
                });
            });
        words.get(wifi_bb_cfg::OFFSET / 4).copied()
    }
}
