//! The pair of the PBUS memory's programming: the ROM's `phy_set_pbus_mem`, its sixty entries and
//! the bounds of its twelve groups, against [`pbus_memory`].

use oer_analysis_journal_run::planes::Mark;
use oer_portable_machine_model::{Direction, JournalLog};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_drivers_radio_phy::pbus_memory;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_testing_models::regions::fe;

use super::{Devices, Pair, Start, Step};

/// The one case: the function takes nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cold;

/// The pair.
pub const PAIR: Pair<Cold> = Pair {
    name: "pbus-memory",
    vendor: "phy_set_pbus_mem",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::pbus_memory",
    start: Start::RomInLibrary,
    first: None,
    arguments: |_| Vec::new(),
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &[Cold],
    fill: 0,
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &["the groups' bounds are not read back to be kept for a wake"],
    expected: super::Expected::Call(expected),
};

fn run_ours<'c>(
    _case: Cold,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    with_sensed_hardware(log, |hardware| pbus_memory(hardware));
    Ok(super::Made::accesses(log))
}

/// The six words of the groups' bounds.
const BOUNDS: [Offset; 6] = [
    Offset::new(0x854),
    Offset::new(0x858),
    Offset::new(0x85c),
    Offset::new(0x860),
    Offset::new(0x864),
    Offset::new(0x868),
];

/// The word of the bounds that `step` accesses in `direction`.
fn of_bounds(step: &Step, direction: Direction) -> Option<Offset> {
    match step {
        Step::Access(access)
            if access.region == fe::REGION
                && access.direction == direction
                && BOUNDS.contains(&access.offset) =>
        {
            Some(access.offset)
        }
        _ => None,
    }
}

/// How ours differs from the vendor's `phy_set_pbus_mem`, computed from the vendor's steps: the
/// vendor's, but
///
/// 1. **the groups' bounds are not read back.** Behind the sixty entries the vendor reads the six
///    words of the bounds (`phy_save_pbus_reg`: `fe+0x854` to `fe+0x868`) into its state, from
///    which its wake writes them again. Ours writes them there from a constant
///    (`restore_group_boundaries`). Such a read is one that no write of the same word follows at
///    once; a read that begins a change of a bound stays.
///
/// SOURCE: ROM_REV0_PHY_SET_PBUS_MEM, ROM_REV0_PHY_SET_PBUS_REG; the owner's word: `CLAUDE.md`, "Set
/// up, take down" (nothing that a set-up read is kept in order to write it back).
fn expected(vendor: &[Step]) -> Vec<Step> {
    let next = vendor.iter().skip(1).map(Some).chain([None]);
    vendor
        .iter()
        .zip(next)
        .filter(|(step, next)| {
            of_bounds(step, Direction::Read).is_none_or(|read| {
                next.and_then(|next| of_bounds(next, Direction::Write)) == Some(read)
            })
        })
        .map(|(step, _)| *step)
        .collect()
}
