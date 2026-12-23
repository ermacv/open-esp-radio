use super::{PHY_GRANT_PROTECT_EVENT, PhyGrantProtect};
use crate::radio::modem::CoexGrantTimerRegisters;
use oer_soc_espressif_esp32s31_pac::{
    coex::{PhyGrantProtectTimer, configuration::Parameter1},
    instances,
};
use oer_soc_espressif_family_radio_coex::CoexPtiTable;
use std::{vec, vec::Vec};

/// The bank after `edges`, from a fill.
fn bank(
    fill: u32,
    edges: impl FnOnce(&mut PhyGrantProtectTimer<oer_portable_machine_mmio::Host<'_>>),
) -> Vec<u32> {
    let mut memory = vec![fill; instances::coex::SIZE.div_ceil(4)];
    let mut timer = PhyGrantProtectTimer::host(&mut memory).expect("host bank fits");
    edges(&mut timer);
    drop(timer);
    memory
}

/// The vendor's request (`coex_core_request(2, 48, 0, 0)`) by the PAC's
/// accessors, each edge by a fresh read.
fn requested<P: oer_portable_machine_mmio::Placement>(timer: &mut PhyGrantProtectTimer<P>) {
    let pti = CoexPtiTable::VENDOR.pti(PHY_GRANT_PROTECT_EVENT).value();
    timer.modify_configuration5(|w| {
        w.set_parameter_1(Parameter1::PhyGrantProtect.into());
    });
    timer.modify_configuration5(|w| {
        w.set_parameter_2(
            oer_portable_values_bounded::bits::U32::new(u32::from(pti)).expect("four bits"),
        );
    });
    timer.modify_configuration5(|w| {
        w.set_primary_tick_image_low_bits(0);
    });
    timer.modify_secondary_target5(|w| {
        w.set_secondary_tick_image_low_bits(0);
    });
    timer.modify_disable_control5(|w| {
        w.clear_disable();
    });
    timer.modify_enable_control5(|w| {
        w.set_enable();
    });
}

/// The vendor's release (`coex_core_release(2, 48)`): enable low, then
/// disable high.
fn withdrawn<P: oer_portable_machine_mmio::Placement>(timer: &mut PhyGrantProtectTimer<P>) {
    timer.modify_enable_control5(|w| {
        w.clear_enable();
    });
    timer.modify_disable_control5(|w| {
        w.set_disable();
    });
}

#[test]
fn the_grant_protect_guard_programs_timer_5_and_its_end_disables_it() {
    for fill in [0, u32::MAX, 0x5a5a_a5a5] {
        let ended = bank(fill, |timer| {
            let mut request =
                PhyGrantProtect::<crate::radio::phy::registers::HostPlacement<'_>>::new(
                    CoexGrantTimerRegisters::new(timer),
                );
            let protected = request.protect();
            drop(protected);
        });
        assert_eq!(
            ended,
            bank(fill, |timer| {
                requested(timer);
                withdrawn(timer);
            }),
            "the guard's end is the release"
        );
    }
}

/// The coexistence block's writes `log` holds, in their order.
fn writes(
    log: &oer_portable_machine_model::JournalLog<oer_portable_machine_model::AsWritten>,
) -> Vec<(u32, u32)> {
    log.accesses()
        .into_iter()
        .filter(|access| {
            access.region == oer_soc_espressif_esp32s31_testing_models::regions::coex::REGION
                && access.direction == oer_portable_machine_model::Direction::Write
        })
        .map(|access| (access.offset.get(), access.value))
        .collect()
}

/// The guard's life over a radio domain on a journal, read from the
/// journal while the guard holds the request: its making writes the
/// vendor's request (timer 5 enabled), its end the vendor's release
/// (timer 5 disabled), each in the order the PAC's accessors write them,
/// and nothing before it.
#[test]
fn the_grant_protect_guard_s_life_is_the_request_then_the_release_in_the_journal() {
    use crate::radio::phy::registers::journal::{RadioMemories, with_phy_module};
    use oer_portable_machine_model::{AsWritten, JournalLog};

    let mut vendor = JournalLog::new(AsWritten);
    let block = vendor.block(
        oer_soc_espressif_esp32s31_testing_models::regions::coex::REGION,
        0,
    );
    let mut timer = PhyGrantProtectTimer::new(
        oer_portable_machine_mmio::Block::hooked(&vendor, block).expect("the block holds timer 5"),
    );
    requested(&mut timer);
    let request = writes(&vendor);
    withdrawn(&mut timer);
    let whole = writes(&vendor);
    drop(timer);

    let mut log = JournalLog::new(AsWritten);
    let memories = RadioMemories::new(&mut log, 0);
    let (before, held) = with_phy_module(&log, memories, |mut module, _sensor| {
        let mut clocked = module.clocked();
        let before = writes(&log);
        let held = {
            let mut loan = clocked.loan();
            let (_hardware, mut grant) = loan.hardware_and_grant();
            let protected = grant.protect();
            let held = writes(&log);
            drop(protected);
            held
        };
        clocked.release();
        (before, held)
    })
    .expect("each memory holds its block's window");
    assert!(!request.is_empty() && whole.len() > request.len());
    assert_eq!(before, [], "nothing is requested before the guard");
    assert_eq!(
        held, request,
        "the guard's making is the request, enable last"
    );
    assert_eq!(writes(&log), whole, "the guard's end is the release");
}
