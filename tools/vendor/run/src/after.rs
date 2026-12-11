//! The second entries: a family's vendor function run in the machine the
//! registration left (`run_after`), against our procedure run after our
//! registration on the same journal and the same `PhyState`. Each side's
//! view holds what it made after its registration.

use oer_chips_esp32s31_hal::radio::{
    domain::PhyHardware,
    phy::registers::journal::{JournalPlacement, with_hardware},
};
use oer_chips_esp32s31_radio_phy::{PhyConfig, PhyState, RomShortDelay, execute_rf_close_with_hal};
use oer_tools_analysis_journal_run::{
    image::Image,
    planes::{self, Mark},
    run,
};
use oer_tools_analysis_riscv_execute::Reg;

use crate::{
    ours::{Counting, to_end},
    registration::{self, Compared, Devices, POLLS},
};

/// A family whose entry runs after the registration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Family {
    /// `phy_close_rf` against `execute_rf_close_with_hal`.
    Close,
}

impl Family {
    /// The vendor's function.
    pub const fn function(self) -> &'static str {
        match self {
            Self::Close => "phy_close_rf",
        }
    }

    /// Ours, by its path.
    pub const fn procedure(self) -> &'static str {
        match self {
            Self::Close => "oer_chips_esp32s31_radio_phy::execute_rf_close_with_hal",
        }
    }

    /// The vendor's arguments.
    ///
    /// - `phy_close_rf`: none. SOURCE: ESP-IDF
    ///   `components/esp_phy/src/phy_init.c`, `phy_close_rf();`.
    pub const fn arguments(self) -> &'static [(Reg, u32)] {
        match self {
            Self::Close => &[],
        }
    }

    /// Our procedure over `hardware` and the `state` our registration
    /// left, its waits on `counter`.
    fn ours(
        self,
        counter: &Counting<'_, Devices>,
        hardware: &mut PhyHardware<'_, JournalPlacement<'_, Devices, Mark>>,
        _state: &mut PhyState,
    ) -> Option<Result<(), String>> {
        match self {
            Self::Close => Some(
                execute_rf_close_with_hal::<RomShortDelay, _>(counter, hardware)
                    .map_err(|error| format!("{error:?}")),
            ),
        }
    }
}

/// Both sides of `family`: ours, our registration then our procedure;
/// the vendor's, `register_chipv7_phy` at `registration` of `image`, then
/// the family's function at `entry`, each call to `hold` taken as
/// `ets_delay_us`.
pub fn compare(
    image: &Image,
    registration: u32,
    entry: u32,
    family: Family,
    hold: Option<u32>,
) -> Compared {
    let (ours_log, memories) = registration::journal();
    let mut begins = 0;
    let ours = {
        let counter = Counting::new(&ours_log);
        let mut state = PhyState::new(PhyConfig::production());
        with_hardware(&ours_log, memories, |hardware| {
            match to_end(registration::ours(&counter, hardware, &mut state), POLLS) {
                Some(Ok(())) => {
                    begins = ours_log.entries().len();
                    family.ours(&counter, hardware, &mut state)
                }
                Some(Err(failed)) => Some(Err(format!("our registration failed: {failed:?}"))),
                None => Some(Err(format!(
                    "our registration did not end within {POLLS} polls"
                ))),
            }
        })
    };
    let (vendor_log, _memories) = registration::journal();
    let (first, second) = run::run_after(
        image,
        (registration, &registration::ARGUMENTS),
        (entry, family.arguments()),
        registration::calls(hold),
        &vendor_log,
    );
    let (vendor, vendor_begins) = match second {
        Some(second) => (second.run, second.begins),
        // The registration's own end stands for the vendor's side.
        None => (first, 0),
    };
    let after =
        |entries: Vec<_>, from: usize| planes::view(entries.get(from..).unwrap_or_default());
    Compared {
        ours,
        ours_view: after(ours_log.entries(), begins),
        vendor,
        vendor_view: after(vendor_log.entries(), vendor_begins),
    }
}
