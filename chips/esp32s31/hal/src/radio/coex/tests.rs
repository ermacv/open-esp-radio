use super::{PHY_GRANT_PROTECT_EVENT, PhyGrantProtect, PhyGrantProtectError};
use crate::radio::modem::CoexGrantTimerRegisters;
use oer_chips_esp32s31_pac::{
    coex::{PhyGrantProtectTimer, configuration::Parameter1},
    instances,
};
use oer_chips_family_radio_coex::CoexPtiTable;
use std::{vec, vec::Vec};

/// The bank after `edges`, from a fill.
fn bank(
    fill: u32,
    edges: impl FnOnce(&mut PhyGrantProtectTimer<oer_portable_mmio::Host<'_>>),
) -> Vec<u32> {
    let mut memory = vec![fill; instances::coex::SIZE.div_ceil(4)];
    let mut timer = PhyGrantProtectTimer::host(&mut memory).expect("host bank fits");
    edges(&mut timer);
    drop(timer);
    memory
}

/// The vendor's request (`coex_core_request(2, 48, 0, 0)`) by the PAC's
/// accessors, each edge by a fresh read.
fn requested(timer: &mut PhyGrantProtectTimer<oer_portable_mmio::Host<'_>>) {
    let pti = CoexPtiTable::VENDOR.pti(PHY_GRANT_PROTECT_EVENT).value();
    timer.modify_configuration5(|w| {
        w.set_parameter_1(Parameter1::PhyGrantProtect.into());
    });
    timer.modify_configuration5(|w| {
        w.set_parameter_2(oer_portable_bounded::bits::U32::new(u32::from(pti)).expect("four bits"));
    });
    timer.modify_configuration5(|w| {
        w.set_primary_tick_image_low_bits(0);
    });
    timer.modify_secondary_target5(|w| {
        w.set_secondary_tick_image_low_bits(0);
    });
    timer.modify_disable_control5(|w| {
        w.set_disable(false);
    });
    timer.modify_enable_control5(|w| {
        w.set_enable(true);
    });
}

/// The vendor's release (`coex_core_release(2, 48)`): enable low, then
/// disable high.
fn withdrawn(timer: &mut PhyGrantProtectTimer<oer_portable_mmio::Host<'_>>) {
    timer.modify_enable_control5(|w| {
        w.set_enable(false);
    });
    timer.modify_disable_control5(|w| {
        w.set_disable(true);
    });
}

#[test]
fn the_grant_protect_request_programs_timer_5_and_its_release_disables_it() {
    for fill in [0, u32::MAX, 0x5a5a_a5a5] {
        let mut protected = false;
        let acquired = bank(fill, |timer| {
            let mut request = PhyGrantProtect::new(
                CoexGrantTimerRegisters::new(timer),
                CoexPtiTable::VENDOR.pti(PHY_GRANT_PROTECT_EVENT),
                &mut protected,
            );
            assert_eq!(request.acquire(), Ok(()));
            assert_eq!(
                request.acquire(),
                Err(PhyGrantProtectError::AlreadyProtected)
            );
        });
        assert!(protected);
        assert_eq!(acquired, bank(fill, requested));

        let released = bank(fill, |timer| {
            let mut request = PhyGrantProtect::new(
                CoexGrantTimerRegisters::new(timer),
                CoexPtiTable::VENDOR.pti(PHY_GRANT_PROTECT_EVENT),
                &mut protected,
            );
            assert_eq!(request.release(), Ok(()));
            assert_eq!(request.release(), Err(PhyGrantProtectError::NotProtected));
        });
        assert!(!protected);
        assert_eq!(released, bank(fill, withdrawn));

        let mut idle = false;
        let withdrawn_idle = bank(fill, |timer| {
            PhyGrantProtect::new(
                CoexGrantTimerRegisters::new(timer),
                CoexPtiTable::VENDOR.pti(PHY_GRANT_PROTECT_EVENT),
                &mut idle,
            )
            .withdraw();
        });
        assert_eq!(
            withdrawn_idle,
            bank(fill, withdrawn),
            "the take-down's form writes the same"
        );
    }
}
