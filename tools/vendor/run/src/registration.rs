//! The registration's entry: the library's `register_chipv7_phy` run over
//! the ROM until its first stop, on the journal over the PHY's models. No
//! side of ours: what the run reaches that nothing defines is the input of
//! the calibration area's task (`tasks/603`, pull request 3), and no model
//! is written for it here.

use oer_chips_esp32s31_hal::radio::phy::{
    devices::{PbusScript, PhyDevices, WifiBaseband},
    registers::journal::{HostIdle, RadioMemories},
};
use oer_tools_analysis_journal_run::{image::Image, planes::Mark, run};
use oer_tools_analysis_riscv_execute::Reg;
use oer_tools_test_journal::{AsWritten, Entry, JournalLog};

/// The library's function.
pub const FUNCTION: &str = "register_chipv7_phy";

/// The names the library calls that neither it nor the ROM defines, each
/// at an address no segment holds.
pub const OUTSIDE: [(&str, u32); 3] = [
    ("phy_printf", 0xfffe_0000),
    ("sprintf", 0xfffe_0010),
    ("rtc_clk_xtal_freq_get", 0xfffe_0020),
];

/// The address given as `init_data`: no segment holds it, so the first
/// read of the table stops the run at its offset.
pub const INIT_DATA: u32 = 0xfffc_0000;
/// The address given as `cal_data`, as `init_data`.
pub const CAL_DATA: u32 = 0xfffc_8000;
/// The bytes after each of the two addresses a stop is named by.
const ARGUMENT_BYTES: u32 = 0x8000;
/// `cal_mode`: a full calibration.
///
/// SOURCE: ESP-IDF `components/esp_phy/include/esp_phy_init.h`,
/// `esp_phy_calibration_mode_t`: `PHY_RF_CAL_FULL = 0x00000002`.
pub const PHY_RF_CAL_FULL: u32 = 2;

/// The arguments: `init_data`, `cal_data`, `cal_mode`.
///
/// SOURCE: ESP-IDF `components/esp_phy/include/esp_private/phy.h`,
/// `int register_chipv7_phy(const esp_phy_init_data_t* init_data,
/// esp_phy_calibration_data_t *cal_data, esp_phy_calibration_mode_t
/// cal_mode)`.
pub const ARGUMENTS: [(Reg, u32); 3] = [
    (Reg::A0, INIT_DATA),
    (Reg::A1, CAL_DATA),
    (Reg::constant::<12>(), PHY_RF_CAL_FULL),
];

/// The models: PBUS idle at its first read, the Wi-Fi baseband enabled.
const fn devices() -> PhyDevices<AsWritten> {
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AsWritten,
    )
}

/// What an address the run stopped at is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Owner {
    /// `init_data`'s byte at this offset.
    InitData(u32),
    /// `cal_data`'s byte at this offset.
    CalData(u32),
    /// A name of [`OUTSIDE`].
    Outside(&'static str),
    /// Nothing the run was given.
    Nothing,
}

/// What `address` is.
pub fn owner(address: u32) -> Owner {
    let within = |base: u32| {
        address
            .checked_sub(base)
            .filter(|&offset| offset < ARGUMENT_BYTES)
    };
    if let Some(offset) = within(INIT_DATA) {
        return Owner::InitData(offset);
    }
    if let Some(offset) = within(CAL_DATA) {
        return Owner::CalData(offset);
    }
    OUTSIDE
        .iter()
        .find(|&&(_, at)| at == address)
        .map_or(Owner::Nothing, |&(name, _)| Owner::Outside(name))
}

/// How the registration's run ended. It has no second side: no verdict
/// of a comparison.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ending {
    /// It stopped: at a read nothing defines, or an instruction outside
    /// the set, or its budget. The report names which.
    Stopped,
    /// It returned, every callee-saved register as given.
    Returned,
    /// It returned with callee-saved registers changed.
    Clobbered,
    /// The machine could not be made.
    Unmade,
}

impl Ending {
    /// Its exit code: 0 stopped (this comparison's result), 1 returned, 2
    /// not run.
    pub const fn code(self) -> u8 {
        match self {
            Self::Stopped => 0,
            Self::Returned | Self::Clobbered => 1,
            Self::Unmade => 2,
        }
    }
}

/// What the run made: how it ended and its accesses on the journal.
pub struct Ran {
    pub run: run::Run,
    /// The journal's accesses, each of a model.
    pub accesses: usize,
    /// The microseconds of each `ets_delay_us` it called.
    pub delays: Vec<u32>,
    /// The samples of its waits: loads that repeated one that changed
    /// nothing.
    pub samples: usize,
}

/// Run `register_chipv7_phy` at `entry` of `image`, each call to `hold`
/// taken as `ets_delay_us`.
pub fn run(image: &Image, entry: u32, hold: Option<u32>) -> Ran {
    let mut log = JournalLog::marked(devices());
    let _placed: RadioMemories = RadioMemories::new(&mut log, 0);
    let run = run::run(image, entry, &ARGUMENTS, hold, &log);
    let entries = log.entries();
    let accesses = entries
        .iter()
        .filter(|entry| matches!(entry, Entry::Access(_)))
        .count();
    let delays = entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Mark(Mark::Hold(micros)) => Some(*micros),
            _ => None,
        })
        .collect();
    let samples = entries
        .iter()
        .filter(|entry| matches!(entry, Entry::Mark(Mark::Repeat)))
        .count();
    Ran {
        run,
        accesses,
        delays,
        samples,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_s_address_is_named_by_what_the_run_was_given() {
        assert_eq!(owner(INIT_DATA), Owner::InitData(0));
        assert_eq!(owner(INIT_DATA + 0x7f), Owner::InitData(0x7f));
        assert_eq!(owner(CAL_DATA - 1), Owner::InitData(ARGUMENT_BYTES - 1));
        assert_eq!(owner(CAL_DATA + 4), Owner::CalData(4));
        assert_eq!(owner(CAL_DATA + ARGUMENT_BYTES), Owner::Nothing);
        assert_eq!(owner(INIT_DATA - 1), Owner::Nothing);
        for (name, address) in OUTSIDE {
            assert_eq!(owner(address), Owner::Outside(name));
            assert_eq!(owner(address + 2), Owner::Nothing);
        }
    }
}
