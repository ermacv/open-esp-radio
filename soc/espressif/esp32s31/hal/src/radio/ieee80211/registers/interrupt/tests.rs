use crate::radio::ieee80211::registers::{HostWords, MacInterruptMask};
use oer_ip_espressif_wifi_mac_block::registers::InterruptEnable;
use oer_portable_machine_mmio::Placement;

#[test]
fn opaque_enables_distinguish_unknown_images_without_writing_the_bank() {
    let mut words = HostWords::filled(0);
    for selected in 0..16 {
        {
            let mut owners = words.owners();
            owners.mac_interrupt_enable.enable.modify_enable(|w| {
                w.assign_bit_6_opaque(selected & 1 != 0)
                    .assign_bit_12_opaque(selected & 2 != 0)
                    .assign_bit_13_opaque(selected & 4 != 0)
                    .assign_bit_23_opaque(selected & 8 != 0);
            });
        }
        let before = words.clone();
        let observed = opaque_interrupt_enable(&words.owners().mac_interrupt_enable.enable);
        assert_eq!(
            observed,
            MacOpaqueInterruptEnables {
                lane_6: selected & 1 != 0,
                lane_12: selected & 2 != 0,
                lane_13: selected & 4 != 0,
                lane_23: selected & 8 != 0,
            }
        );
        assert!(before.changes(&words).is_empty());
    }
}

#[test]
fn rx_selection_keeps_only_sampled_selected_lanes() {
    use super::{MacRxInterrupts, MacRxLane};
    for selected in [
        MacRxInterrupts::EMPTY,
        MacRxInterrupts::all(),
        MacRxLane::Auxiliary5.set(),
        MacRxLane::Success.set(),
        MacRxLane::Auxiliary24.set(),
    ] {
        for initial in [0, u32::MAX] {
            let mut words = HostWords::filled(initial);
            let sample = words
                .owners()
                .mac_interrupt_events
                .mac_interrupt_status()
                .retain_rx_causes(selected);
            let expected = if initial == 0 {
                MacRxInterrupts::EMPTY
            } else {
                selected
            };
            assert_eq!(sample.rx_causes(), expected);
            assert!(!sample.observation().has_unhandled_event());
            let bits = sample.bits();
            assert_eq!(
                bits.count_ones(),
                u32::from(expected.contains(MacRxLane::Auxiliary5))
                    + u32::from(expected.contains(MacRxLane::Success))
                    + u32::from(expected.contains(MacRxLane::Auxiliary24))
            );
            let before = words.clone();
            words
                .owners()
                .mac_interrupt_events
                .acknowledge_mac_interrupts(sample);
            assert_eq!(
                values(&before.changes(&words), "interrupt_events"),
                if initial == 0 {
                    std::vec![]
                } else {
                    std::vec![bits]
                }
            );
            assert!(
                before
                    .changes(&words)
                    .iter()
                    .all(|(part, _, _)| *part == "interrupt_events")
            );
        }
    }
}

#[test]
fn individual_rx_enables_preserve_unrelated_delivery_and_raw_observation() {
    use super::MacRxLane;
    let mut words = HostWords::filled(u32::MAX);
    let mut owners = words.owners();
    owners
        .mac_interrupt_enable
        .set_mac_rx_interrupt_enable(MacRxLane::Auxiliary24.set());
    assert_eq!(
        rx_interrupt_enable(&owners.mac_interrupt_enable.enable),
        MacRxLane::Auxiliary24.set()
    );
    assert!(
        owners
            .mac_interrupt_enable
            .enable
            .read_enable()
            .tx_complete()
    );
    assert!(
        owners
            .mac_interrupt_enable
            .enable
            .read_enable()
            .fatal_assertion()
    );
    let raw = owners.mac_interrupt_events.mac_interrupt_raw();
    assert_eq!(raw.bits(), u32::MAX);
    assert_eq!(raw.fatal_assertion_raw(), Some(raw.bits()));
}

/// The value each changed word of one part holds, in memory order.
fn values(changes: &[(&'static str, usize, u32)], part: &str) -> std::vec::Vec<u32> {
    changes
        .iter()
        .filter(|(changed, _, _)| *changed == part)
        .map(|(_, _, value)| *value)
        .collect()
}

#[test]
fn publishing_the_station_mask_writes_its_image_and_reads_back_as_station() {
    let before = HostWords::filled(0);
    let mut after = before.clone();
    {
        let mut owners = after.owners();
        owners
            .mac_interrupt_enable
            .publish_mac_interrupt_mask(MacInterruptMask::STATION);
        let enable = owners.mac_interrupt_enable.enable.read_enable();
        assert!(enable.tx_complete() && !enable.tx_queue_collision());
        assert_eq!(
            observe_mac_interrupt_enable(&owners.mac_interrupt_enable.enable),
            MacInterruptEnableState::Station
        );
    }
    let changes = before.changes(&after);
    assert_eq!(
        values(&changes, "interrupt_enable"),
        [MacInterruptMask::STATION.bits()]
    );
    assert_eq!(changes.len(), 1);
}

#[test]
fn the_power_bank_enables_the_station_tbtt_alone() {
    let before = HostWords::filled(0);
    let mut after = before.clone();
    after
        .owners()
        .power_interrupt
        .enable_station_tbtt_interrupt();
    let changes = before.changes(&after);
    assert_eq!(values(&changes, "power_interrupt_enable"), [1 << 3]);
    assert_eq!(changes.len(), 1);
}

#[test]
fn masking_a_bank_writes_the_zero_enable_and_clears_nothing() {
    let before = HostWords::filled(u32::MAX);
    let mut after = before.clone();
    {
        let mut owners = after.owners();
        owners.mac_interrupt_enable.mask_all_mac_interrupts();
        owners.power_interrupt.mask_all_power_interrupts();
        assert_eq!(
            observe_mac_interrupt_enable(&owners.mac_interrupt_enable.enable),
            MacInterruptEnableState::Disabled
        );
    }
    let changes = before.changes(&after);
    // One enable word per bank, each now zero; no clear word is stored.
    assert_eq!(values(&changes, "interrupt_enable"), [0]);
    assert_eq!(values(&changes, "power_interrupt_enable"), [0]);
    assert_eq!(changes.len(), 2);
}

/// What stands in RAW is stored into the clear word, no lane more; STATUS,
/// which a mask empties, is not asked.
#[test]
fn clearing_power_masks_the_bank_and_acknowledges_what_stands_in_raw() {
    const STANDING: u32 = 0x0002_0018;
    let raw = oer_soc_espressif_esp32s31_pac::modem_pwr::raw::OFFSET / size_of::<u32>();
    let mut before = HostWords::filled(0);
    before.power_interrupt_enable.fill(u32::MAX);
    before.power_interrupt_events[raw] = STANDING;
    let mut after = before.clone();
    after
        .owners()
        .power_interrupt
        .clear_standing_power_interrupts();
    let changes = before.changes(&after);
    assert_eq!(values(&changes, "power_interrupt_enable"), [0]);
    assert_eq!(
        changes
            .iter()
            .filter(|(part, _, _)| *part == "power_interrupt_events")
            .map(|(_, offset, value)| (*offset, *value))
            .collect::<std::vec::Vec<_>>(),
        [(
            oer_soc_espressif_esp32s31_pac::modem_pwr::clear::OFFSET,
            STANDING
        )]
    );
    assert_eq!(changes.len(), 2);
}

#[test]
fn raw_acknowledgement_does_not_select_a_fatal_cause_arriving_after_the_sample() {
    let mut words = HostWords::filled(u32::MAX);
    words.interrupt_events
        [oer_ip_espressif_wifi_mac_block::registers::raw::OFFSET / size_of::<u32>()] &=
        !oer_ip_espressif_wifi_mac_block::registers::raw::FATAL_ASSERTION_MASK;
    let sample = {
        let mut owners = words.owners();
        owners.mac_interrupt_enable.mask_all_mac_interrupts();
        owners.mac_interrupt_events.mac_interrupt_raw()
    };
    assert_eq!(sample.fatal_assertion_raw(), None);
    let sampled_bits = sample.0.bits();
    words.interrupt_events
        [oer_ip_espressif_wifi_mac_block::registers::raw::OFFSET / size_of::<u32>()] |=
        oer_ip_espressif_wifi_mac_block::registers::raw::FATAL_ASSERTION_MASK;
    assert!(
        words
            .owners()
            .mac_interrupt_events
            .mac_interrupt_raw()
            .fatal_assertion_raw()
            .is_some()
    );
    let before_clear = words.clone();
    words
        .owners()
        .mac_interrupt_events
        .acknowledge_mac_interrupt_raw(sample);
    // The host storage records the clear word; its exact value must be the
    // old sample, excluding the new fatal cause. W1C itself is modelled in MAC.
    assert_eq!(
        values(&before_clear.changes(&words), "interrupt_events"),
        [sampled_bits]
    );
}

#[test]
fn the_rx_delivery_group_masks_and_unmasks_alone() {
    let mut words = HostWords::filled(0);
    let mut owners = words.owners();
    owners
        .mac_interrupt_enable
        .publish_mac_interrupt_mask(MacInterruptMask::STATION);
    owners.mac_interrupt_enable.mask_rx_delivery_interrupts();
    let enable = owners.mac_interrupt_enable.enable.read_enable();
    assert!(
        !(enable.rx_success() == oer_ip_espressif_wifi_mac_block::registers::enable::RxSuccess::Enabled)
            && !(enable.rx_associated_auxiliary_5()
                == oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary5::Enabled)
    );
    assert!(enable.tx_complete(), "TX stays live");
    owners.mac_interrupt_enable.unmask_rx_delivery_interrupts();
    assert_eq!(
        observe_mac_interrupt_enable(&owners.mac_interrupt_enable.enable),
        MacInterruptEnableState::Station
    );
}

#[test]
fn an_empty_sample_acknowledges_nothing() {
    let before = HostWords::filled(0);
    let mut after = before.clone();
    {
        let mut owners = after.owners();
        let snapshot = owners.mac_interrupt_events.mac_interrupt_status();
        assert!(snapshot.observation().is_empty());
        owners
            .mac_interrupt_events
            .acknowledge_mac_interrupts(snapshot);
        let snapshot = owners.power_interrupt.power_interrupt_status();
        assert!(snapshot.observation().is_empty());
        owners
            .power_interrupt
            .acknowledge_power_interrupts(snapshot);
    }
    // The empty acknowledgements store zero over the zero clear words.
    assert!(before.changes(&after).is_empty());
}

#[test]
fn a_full_status_reads_every_cause() {
    let mut words = HostWords::filled(u32::MAX);
    let owners = words.owners();
    let observation = owners
        .mac_interrupt_events
        .mac_interrupt_status()
        .observation();
    use super::{MacInterruptCause, MacPowerInterruptCause};
    assert!(
        observation
            .work_events()
            .contains(MacInterruptCause::TxComplete)
    );
    assert!(
        observation
            .work_events()
            .contains(MacInterruptCause::TxQueueCollision)
    );
    assert!(
        observation
            .work_events()
            .contains(MacInterruptCause::RxSuccess)
    );
    assert!(
        observation
            .work_events()
            .contains(MacInterruptCause::TxTimeout)
    );
    assert!(observation.has_auxiliary_event() && observation.has_unhandled_event());
    assert_eq!(
        owners
            .mac_interrupt_events
            .mac_interrupt_raw()
            .fatal_assertion_raw(),
        Some(u32::MAX)
    );
    let power = owners
        .power_interrupt
        .power_interrupt_status()
        .observation();
    assert!(
        power.contains(MacPowerInterruptCause::StaTbtt)
            && power.contains(MacPowerInterruptCause::Unhandled)
    );
    assert!(
        power.contains(MacPowerInterruptCause::TsfTimer0)
            && power.contains(MacPowerInterruptCause::TsfTimer3)
    );
}

#[test]
fn preparing_a_connected_station_clears_the_beacon_filter_control_alone() {
    let before = HostWords::filled(u32::MAX);
    let mut after = before.clone();
    {
        let mut owners = after.owners();
        let _prepared = owners.registers.prepare_connected_sta_without_power_save();
        let control = owners
            .registers
            .mac
            .wifi_mac_sta_beacon_filter
            .read_sta_beacon_filter_control();
        assert!(!control.beacon_filter_enable());
        assert!(!control.broadcast_wakeup_enable());
        assert!(!control.unicast_wakeup_enable());
        assert!(control.abort_enable(), "kept");
        assert_ne!(control.abort_length().get(), 0, "kept");
        assert_ne!(control.bits_16_31_opaque(), 0, "kept");
    }
    // The interrupt enable word is the receive port's: it is not written here.
    let changes = before.changes(&after);
    assert!(values(&changes, "interrupt_enable").is_empty());
    assert_eq!(changes.len(), 1);
}

#[test]
fn fatal_raw_is_visible_while_status_and_delivery_are_masked() {
    let mut words = HostWords::filled(0);
    words.interrupt_events
        [oer_ip_espressif_wifi_mac_block::registers::raw::OFFSET / size_of::<u32>()] =
        oer_ip_espressif_wifi_mac_block::registers::raw::FATAL_ASSERTION_MASK;
    let mut owners = words.owners();
    owners.mac_interrupt_enable.mask_all_mac_interrupts();
    assert!(
        owners
            .mac_interrupt_events
            .mac_interrupt_status()
            .observation()
            .is_empty()
    );
    assert_eq!(
        observe_mac_interrupt_enable(&owners.mac_interrupt_enable.enable),
        MacInterruptEnableState::Disabled
    );
    assert!(
        owners
            .mac_interrupt_events
            .mac_interrupt_raw()
            .fatal_assertion_raw()
            .is_some()
    );
}

// What the writers left in ENABLE, read from the register image: the HAL
// keeps no read of what it wrote.

/// Classified field-level readback of the MAC interrupt enable register.
///
/// Unknown images are retained as an explicit state instead of reconstructing
/// a handwritten integer register image from the generated field accessors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MacInterruptEnableState {
    /// Every interrupt-enable field is clear.
    Disabled,
    /// Station primary mask with TX queue collision disabled.
    Station,
    /// A field combination outside the reviewed writable images.
    Unknown,
}

/// Independently observed delivery enables whose physical causes remain opaque.
/// These are values from one ENABLE read, with no acknowledgement authority.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct MacOpaqueInterruptEnables {
    lane_6: bool,
    lane_12: bool,
    lane_13: bool,
    lane_23: bool,
}

fn observe_mac_interrupt_enable<P: Placement>(
    interrupt: &InterruptEnable<P>,
) -> MacInterruptEnableState {
    let enable = interrupt.read_enable();
    let fixed_clear = enable.bits_0_4_opaque().get() == 0
        && !enable.tx_queue_collision()
        && enable.bits_9_10_opaque().get() == 0
        && !enable.sta_beacon_filter()
        && enable.bits_16_18_opaque().get() == 0
        && !enable.bit_12_opaque()
        && !enable.bit_13_opaque()
        && !enable.bit_20_opaque()
        && !enable.bit_22_opaque()
        && enable.bits_25_26_opaque().get() == 0
        && enable.bits_29_31_opaque().get() == 0;
    let station_fields = [
        (enable.rx_associated_auxiliary_5()
            == oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary5::Enabled),
        enable.bit_6_opaque(),
        enable.tx_complete(),
        enable.watchdog(),
        (enable.rx_success()
            == oer_ip_espressif_wifi_mac_block::registers::enable::RxSuccess::Enabled),
        enable.tx_timeout(),
        enable.fatal_assertion(),
        enable.bit_23_opaque(),
        (enable.rx_associated_auxiliary_24()
            == oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary24::Enabled),
        enable.wdev_timer_0(),
        enable.wdev_timer_1(),
    ];
    if fixed_clear && station_fields.iter().all(|set| !set) {
        MacInterruptEnableState::Disabled
    } else if fixed_clear && station_fields.iter().all(|set| *set) {
        MacInterruptEnableState::Station
    } else {
        MacInterruptEnableState::Unknown
    }
}

fn opaque_interrupt_enable<P: Placement>(
    interrupt: &InterruptEnable<P>,
) -> MacOpaqueInterruptEnables {
    let value = interrupt.read_enable();
    MacOpaqueInterruptEnables {
        lane_6: value.bit_6_opaque(),
        lane_12: value.bit_12_opaque(),
        lane_13: value.bit_13_opaque(),
        lane_23: value.bit_23_opaque(),
    }
}

fn rx_interrupt_enable<P: Placement>(interrupt: &InterruptEnable<P>) -> super::MacRxInterrupts {
    use super::{MacRxInterrupts, MacRxLane};
    let value = interrupt.read_enable();
    MacRxInterrupts::of_present([
        (
            value.rx_associated_auxiliary_5()
                == oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary5::Enabled,
            MacRxLane::Auxiliary5,
        ),
        (
            value.rx_success() == oer_ip_espressif_wifi_mac_block::registers::enable::RxSuccess::Enabled,
            MacRxLane::Success,
        ),
        (
            value.rx_associated_auxiliary_24()
                == oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary24::Enabled,
            MacRxLane::Auxiliary24,
        ),
    ])
}

#[test]
fn the_seen_set_names_each_observed_cause_and_side_event() {
    use super::{MacInterruptSeen, MacInterruptSeenSet};
    let mut words = HostWords::filled(u32::MAX);
    let seen = words
        .owners()
        .mac_interrupt_events
        .mac_interrupt_status()
        .observation()
        .seen();
    let fatal = MacInterruptSeen::FatalAssertion
        .set()
        .union(MacInterruptSeen::FatalWordNotKept.set());
    assert_eq!(
        seen,
        MacInterruptSeenSet::all().without(fatal),
        "every cause and side event; the fatal members are the handler's"
    );
    use super::{MacInterruptCause, MacInterruptObservation, MacInterruptSideEvent};
    let one = MacInterruptObservation::from_semantic_events(
        MacInterruptCause::RxSuccess.set(),
        MacInterruptSideEvent::Auxiliary.set(),
    );
    assert_eq!(
        one.seen(),
        MacInterruptSeen::RxSuccess
            .set()
            .union(MacInterruptSeen::Auxiliary.set())
    );
}
