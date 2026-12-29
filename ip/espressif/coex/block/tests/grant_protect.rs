//! The PHY's request on a journal of register accesses, against the registers' accessors.

use oer_ip_espressif_coex_block::{
    grant_protect::{Priority, clocks},
    registers::{GrantProtect, SIZE},
};
use oer_portable_machine_mmio::{Block, ClockedBy, hook::Hooked};
use oer_portable_machine_model::{JournalLog, OneBlock, compare_runs};
use oer_portable_values_bounded::bits::U32;

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}

/// The block's clock, which a journal's memory does not ask for.
struct Clock;

impl ClockedBy<clocks::Function, Clock> for Hooked<'_, Log, Unit> {}

type Log = JournalLog<OneBlock, Withdrawn>;

/// The guard ends here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Withdrawn;

fn timer(log: &Log) -> GrantProtect<Hooked<'_, Log, Unit>> {
    GrantProtect::new(Block::hooked_at(log, Unit))
}

/// The request's writes stand while its guard lives, the withdrawal's two follow at its end, and
/// every bit that no field of them names is kept.
///
/// SOURCE(esp32s31): BLOB_LIBCOEX_HW_TIMER, BLOB_LIBCOEX_PHY_GRANT_PROTECT.
#[test]
fn the_request_stands_as_long_as_its_guard() {
    for fill in [0, u32::MAX] {
        let parted = compare_runs(
            || OneBlock(&oer_ip_espressif_testing_words::COEX),
            |log| {
                log.fill(fill);
                let mut timer = timer(log);
                let mut clocked = timer.clocked(&Clock);
                assert_eq!(log.accesses(), []);
                let requested = clocked.request(Priority::constant::<9>());
                log.mark(Withdrawn);
                drop(requested);
            },
            |log| {
                log.fill(fill);
                let mut timer = timer(log);
                timer.modify_configuration5(|w| {
                    w.set_parameter_1(U32::ZERO);
                });
                timer.modify_configuration5(|w| {
                    w.set_parameter_2(U32::constant::<9>());
                });
                timer.modify_configuration5(|w| {
                    w.set_primary_tick_image(U32::ZERO);
                });
                timer.modify_secondary_target5(|w| {
                    w.set_secondary_tick_image(U32::ZERO);
                });
                timer.modify_disable_control5(|w| {
                    w.clear_disable();
                });
                timer.modify_enable_control5(|w| {
                    w.set_enable();
                });
                log.mark(Withdrawn);
                timer.modify_enable_control5(|w| {
                    w.clear_enable();
                });
                timer.modify_disable_control5(|w| {
                    w.set_disable();
                });
            },
        );
        assert_eq!(parted, None, "over {fill:#x}");
    }
}
