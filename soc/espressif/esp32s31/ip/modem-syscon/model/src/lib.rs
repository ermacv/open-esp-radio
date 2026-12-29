//! The modem's Wi-Fi enable as a device model for the journal of register accesses: told of the
//! writes of its word, it answers its reads.
#![no_std]
#![forbid(unsafe_code)]

use core::cell::Cell;

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{
    Access, BlockWords, Direction, Probe, Read, Region, Write, offset,
};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::Reset,
    instances,
    modem_syscon::{ModemSysconRadio, ModemSysconResets, modem_rst_conf, wifi_bb_cfg},
};

/// The words of the modem's system configuration a copy holds.
const MODEM_SYSCON_WORDS: usize = instances::modem_syscon::SIZE / 4;

/// Whether `word` written at `offset` of `region` holds the Wi-Fi baseband's reset line set
/// (`MODEM_SYSCON.MODEM_RST_CONF.RST_WIFIBB`).
pub fn resets_the_baseband(region: Region, offset: Offset, word: u32) -> bool {
    region == Region::of::<instances::ModemSyscon>()
        && offset.get() / 4 == offset!(modem_rst_conf::OFFSET).get() / 4
        && word & modem_rst_conf::RST_WIFIBB_MASK != 0
}

/// [`resets_the_baseband`] of a record's `access`.
pub fn is_a_reset_of_the_baseband(access: &Access) -> bool {
    let line = access.by(|at| {
        ModemSysconResets::<Hooked<'_, Probe, instances::ModemSyscon>>::new(Block::hooked(at))
            .read_modem_rst_conf()
            .rst_wifibb()
    });
    access.direction == Direction::Write && line == Some(Reset::Asserted)
}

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

    /// `read` comes: the configuration word holds what was
    /// written, with the Wi-Fi baseband's enable as it stands.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if read.offset.get() / 4 != offset!(wifi_bb_cfg::OFFSET).get() / 4 {
            return;
        }
        let enable = match self.wifi_baseband.get() {
            WifiBaseband::Enabled => wifi_bb_cfg::WifiEnable::Enabled,
            WifiBaseband::Disabled => wifi_bb_cfg::WifiEnable::Disabled,
        };
        block.put(
            read.offset,
            wifi_bb_cfg::WIFI_ENABLE_MASK,
            enable.register_bits(),
        );
    }
}
