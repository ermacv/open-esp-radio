use super::*;
use crate::{PhyConfig, PhyState};
use core::mem::MaybeUninit;
use oer_portable_memory::Occupied;

fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

#[test]
fn a_registered_state_never_tracked_is_due_at_once() {
    let state = PhyState::new(PhyConfig::esp32s31_default());
    assert_eq!(tracking_due(&state, at(0)), Tracking::Due);
}

#[test]
fn a_pass_is_due_once_more_than_the_period_has_passed() {
    let mut state = PhyState::new(PhyConfig::esp32s31_default());
    state.mark_tracked(at(5_000_000));
    assert_eq!(
        tracking_due(&state, at(5_000_000)),
        Tracking::NotBefore(at(6_000_000))
    );
    assert_eq!(
        tracking_due(&state, at(6_000_000)),
        Tracking::NotBefore(at(6_000_000)),
        "exactly the period is not more than it"
    );
    assert_eq!(tracking_due(&state, at(6_000_001)), Tracking::Due);
}

#[test]
fn an_instant_before_the_last_pass_waits_for_the_period() {
    let mut state = PhyState::new(PhyConfig::esp32s31_default());
    state.mark_tracked(at(5_000_000));
    assert_eq!(
        tracking_due(&state, at(1)),
        Tracking::NotBefore(at(6_000_000))
    );
}

type Radio = oer_chips_esp32s31_hal::radio::domain::RadioDomain;

/// A test's own memory for a split's domain.
fn domain_place() -> &'static mut MaybeUninit<Radio> {
    std::boxed::Box::leak(std::boxed::Box::new(MaybeUninit::uninit()))
}

/// The one right of a fresh split, with what the reunion takes back.
fn split() -> (
    Occupied<'static, Radio>,
    oer_chips_esp32s31_hal::system::root::ProtocolPartitions,
) {
    oer_chips_esp32s31_hal::system::root::RadioHardware::for_host_test().split(domain_place())
}

/// The proof a completed registration gives, from the fill's: a host test
/// holds the PHY module without the domain's MMIO.
fn registered(cold: RfCold<ChipPhy>) -> RfOpen<ChipPhy> {
    let _free = cold.into_module();
    RfOpen::held(PhyModuleHeld::for_host_test())
}

/// The proof a completed close gives, from the open one's.
fn closed(open: RfOpen<ChipPhy>) -> RfClosed<ChipPhy> {
    let _held = open.into_module();
    RfClosed::free(PhyModuleFree::for_host_test())
}

/// The proof a completed wake gives, from the closed one's.
fn woken(closed: RfClosed<ChipPhy>) -> RfOpen<ChipPhy> {
    registered(RfCold {
        module: closed.into_module(),
    })
}

/// A place from a fresh split's right and PHY module.
fn place(
    partitions: oer_chips_esp32s31_hal::system::root::ProtocolPartitions,
    memory: &mut MaybeUninit<PhyState>,
) -> PhyPlace<'_, ChipPhy> {
    PhyPlace::new(partitions.phy, partitions.phy_module, memory)
}

#[test]
fn the_last_pass_outlives_rf_closed() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let (mut phy, cold) = place(partitions, &mut memory).fill();
    phy.state_mut().mark_tracked(at(7));
    let closed = closed(registered(cold));
    assert_eq!(phy.state(&closed).tracked_at(), Some(at(7)));
    let open = woken(closed);
    assert_eq!(phy.state(&open).tracked_at(), Some(at(7)));
}

#[test]
fn the_calibration_cache_is_the_live_state_s() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let (mut phy, cold) = place(partitions, &mut memory).fill();
    let open = registered(cold);
    let identity = crate::PhyCalibrationIdentity {
        rf_cal_version: 7,
        base_mac_address: [1, 2, 3, 4, 5, 6],
        mac_extension: 0x0908,
    };
    let before = *phy.calibration_cache(&open, identity).snapshot();
    // A later write to the registered state is in the next capture: the
    // reading is of the state as it is, not of the registration's end.
    phy.state_mut().apply_rc_calibration(45);
    let after = phy.calibration_cache(&open, identity);
    assert!(after.matches(identity));
    assert_ne!(*after.snapshot(), before);
    assert_eq!(
        after.snapshot(),
        phy.state(&open).calibration_cache(identity).snapshot()
    );
}

#[test]
fn a_failed_operation_s_right_empties_the_place_for_the_next_fill() {
    let (mut radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let (mut phy, cold) = place(partitions, &mut memory).fill();
    phy.state_mut().mark_tracked(at(3));
    // A failed registration released the module and consumed the proof:
    // the right to empty the place is what is left.
    let vacate = Vacate::free(cold.into_module());
    let (phy, cold) = phy.vacate(&mut radio, vacate).fill();
    assert_eq!(
        phy.state(&registered(cold)).tracked_at(),
        None,
        "the next fill's state is new"
    );
}

/// A failure that left the PHY module held leaves the same right as one
/// that released it; the held one is the vacate's to release, which the
/// target's domain does (no host test reaches its MMIO).
#[test]
fn a_failed_operation_leaves_its_right_with_the_module_as_it_left_it() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let (_phy, cold) = place(partitions, &mut memory).fill();
    let held = registered(cold).fail();
    assert!(matches!(held.module, FailedModule::Held(_)));
    let free = Vacate::<ChipPhy>::free(PhyModuleFree::for_host_test());
    assert!(matches!(free.module, FailedModule::Free(_)));
}

#[test]
fn a_place_filled_and_not_registered_empties_with_its_cold_proof() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let (mut phy, cold) = place(partitions, &mut memory).fill();
    phy.state_mut().mark_tracked(at(9));
    let (phy, cold) = phy.empty(cold).fill();
    assert_eq!(phy.state(&registered(cold)).tracked_at(), None);
}

#[test]
fn a_threshold_needs_a_registration_and_reaches_the_state() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let (mut phy, cold) = place(partitions, &mut memory).fill();
    let open = registered(cold);
    phy.set_calibration_threshold(&open, crate::CalibrationThreshold::Diagnostic(0));
    assert_eq!(
        phy.state(&open)
            .temperature_tracking_debug()
            .calibration_threshold_override(),
        Some(0)
    );
}

#[test]
fn the_right_goes_back_to_the_reunion_and_the_next_split_hands_it_out_again() {
    let (radio, partitions) = split();
    let oer_chips_esp32s31_hal::system::root::ProtocolPartitions {
        wifi,
        wifi_coex,
        phy: right,
        phy_module,
    } = partitions;
    let mut memory = MaybeUninit::uninit();
    let (phy, cold) = PhyPlace::new(right, phy_module, &mut memory).fill();
    let (right, phy_module) = phy.empty(cold).into_right();
    let hardware = oer_chips_esp32s31_hal::system::root::RadioHardware::reunite(
        radio,
        oer_chips_esp32s31_hal::system::root::ProtocolPartitions {
            wifi,
            wifi_coex,
            phy: right,
            phy_module,
        },
    )
    .unwrap_or_else(|_| panic!("an idle split reunites"));
    let (_radio, partitions) = hardware.split(domain_place());
    let _place = place(partitions, &mut memory);
}
