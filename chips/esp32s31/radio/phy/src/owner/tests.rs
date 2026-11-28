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

/// The view a completed registration gives: a host test marks the handle
/// touched and holds no module, the domain's MMIO being the target's.
fn registered<'h, 's>(
    phy: &'h mut PhyHandle<'s, ChipPhy>,
    cold: RfCold<ChipPhy>,
) -> RfOpen<'h, 's, ChipPhy> {
    cold.spend();
    phy.touch();
    RfOpen::of(phy)
}

/// The view a completed close gives, from the open one.
fn closed<'h, 's>(open: RfOpen<'h, 's, ChipPhy>) -> RfClosed<'h, 's, ChipPhy> {
    RfClosed::of(open.into_handle())
}

/// The view a completed wake gives, from the closed one.
fn woken<'h, 's>(closed: RfClosed<'h, 's, ChipPhy>) -> RfOpen<'h, 's, ChipPhy> {
    RfOpen::of(closed.into_handle())
}

/// A place from a fresh split's right.
fn place(
    partitions: oer_chips_esp32s31_hal::system::root::ProtocolPartitions,
    memory: &mut MaybeUninit<PhyState>,
) -> PhyPlace<'_, ChipPhy> {
    PhyPlace::new(partitions.phy, memory)
}

#[test]
fn the_last_pass_outlives_rf_closed() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let (mut phy, cold) = place(partitions, &mut memory).fill();
    phy.parts().0.mark_tracked(at(7));
    let closed = closed(registered(&mut phy, cold));
    assert_eq!(closed.state().tracked_at(), Some(at(7)));
    let open = woken(closed);
    assert_eq!(open.state().tracked_at(), Some(at(7)));
}

#[test]
fn the_calibration_cache_is_the_live_state_s() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let (mut phy, cold) = place(partitions, &mut memory).fill();
    let open = registered(&mut phy, cold);
    let identity = crate::PhyCalibrationIdentity {
        rf_cal_version: 7,
        base_mac_address: [1, 2, 3, 4, 5, 6],
        mac_extension: 0x0908,
    };
    let before = *open.calibration_cache(identity).snapshot();
    // A later write to the registered state is in the next capture: the
    // reading is of the state as it is, not of the registration's end.
    let phy = open.into_handle();
    phy.parts().0.apply_rc_calibration(45);
    let open = RfOpen::of(phy);
    let after = open.calibration_cache(identity);
    assert!(after.matches(identity));
    assert_ne!(*after.snapshot(), before);
    assert_eq!(
        after.snapshot(),
        open.state().calibration_cache(identity).snapshot()
    );
}

/// A registration touches the handle; the fill's and a never registered
/// place's do not: what the take-down reads.
#[test]
fn only_a_registration_touches_the_hardware() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let (mut phy, cold) = place(partitions, &mut memory).fill();
    assert_eq!(phy.hardware(), Hardware::Untouched);
    let open = registered(&mut phy, cold);
    let closed = closed(open);
    let _ = closed.state();
    assert_eq!(phy.hardware(), Hardware::Touched);
    let (phy, _cold) = phy.into_place().fill();
    assert_eq!(phy.hardware(), Hardware::Untouched, "the next fill is new");
}

#[test]
fn a_place_filled_and_not_registered_empties_with_its_cold_permit() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let (mut phy, cold) = place(partitions, &mut memory).fill();
    phy.parts().0.mark_tracked(at(9));
    let (mut phy, cold) = phy.empty(cold).fill();
    assert_eq!(registered(&mut phy, cold).state().tracked_at(), None);
}

#[test]
fn a_threshold_reaches_the_registered_state() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let (mut phy, cold) = place(partitions, &mut memory).fill();
    let mut open = registered(&mut phy, cold);
    open.set_calibration_threshold(crate::CalibrationThreshold::Diagnostic(0));
    assert_eq!(
        open.state()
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
    } = partitions;
    let mut memory = MaybeUninit::uninit();
    let (phy, cold) = PhyPlace::new(right, &mut memory).fill();
    let right = phy.empty(cold).into_right();
    let hardware = oer_chips_esp32s31_hal::system::root::RadioHardware::reunite(
        radio,
        oer_chips_esp32s31_hal::system::root::ProtocolPartitions {
            wifi,
            wifi_coex,
            phy: right,
        },
    );
    let (_radio, partitions) = hardware.split(domain_place());
    let _place = place(partitions, &mut memory);
}
