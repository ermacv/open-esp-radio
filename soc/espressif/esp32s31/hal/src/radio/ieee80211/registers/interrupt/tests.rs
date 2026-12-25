use crate::radio::ieee80211::registers::HostWords;

/// The value each changed word of one part holds, in memory order.
fn values(changes: &[(&'static str, usize, u32)], part: &str) -> std::vec::Vec<u32> {
    changes
        .iter()
        .filter(|(changed, _, _)| *changed == part)
        .map(|(_, _, value)| *value)
        .collect()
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
fn masking_the_power_bank_writes_the_zero_enable_and_clears_nothing() {
    let before = HostWords::filled(u32::MAX);
    let mut after = before.clone();
    {
        let mut owners = after.owners();
        owners.power_interrupt.mask_all_power_interrupts();
    }
    let changes = before.changes(&after);
    // Its enable word, now zero; no clear word is stored.
    assert_eq!(values(&changes, "power_interrupt_enable"), [0]);
    assert_eq!(changes.len(), 1);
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
    assert!(
        observation
            .seen()
            .contains(super::MacInterruptSeen::FatalAssertion)
    );
    assert_eq!(
        owners.mac_interrupt_events.mac_interrupt_raw_word(),
        u32::MAX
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
            .sta_beacon_filter
            .read_sta_beacon_filter_control();
        assert!(!control.beacon_filter_enable());
        assert!(!control.broadcast_wakeup_enable());
        assert!(!control.unicast_wakeup_enable());
        assert!(control.abort_enable(), "kept");
        assert_ne!(control.abort_length().get(), 0, "kept");
        assert_ne!(control.bits_16_31_opaque(), 0, "kept");
    }
    // The interrupt enable word is a constant of the MAC's opening: it is not written here.
    let changes = before.changes(&after);
    assert!(values(&changes, "wifi_mac_interrupt_enable").is_empty());
    assert_eq!(changes.len(), 1);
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
    let handlers = MacInterruptSeen::FatalWordNotKept
        .set()
        .union(MacInterruptSeen::Standing.set())
        .union(MacInterruptSeen::Nothing.set());
    assert_eq!(
        seen,
        MacInterruptSeenSet::all().without(handlers),
        "every cause and side event; the others are the handler's"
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

/// Each cause is compared by its own bit, also the two that an observation calls auxiliary.
#[test]
fn a_cause_is_up_again_by_its_bit_alone() {
    let status = oer_ip_espressif_wifi_mac_block::registers::status::OFFSET / size_of::<u32>();
    for cleared_bit in 0..32 {
        for bit in 0..32 {
            let mut words = HostWords::filled(0);
            words.interrupt_events[status] = 1 << cleared_bit;
            let cleared = {
                let mut owners = words.owners();
                let sample = owners.mac_interrupt_events.mac_interrupt_status();
                owners
                    .mac_interrupt_events
                    .acknowledge_mac_interrupts(sample)
            };
            words.interrupt_events[status] = 1 << bit;
            let sample = words.owners().mac_interrupt_events.mac_interrupt_status();
            assert!(!sample.is_empty());
            assert_eq!(sample.holds_again(cleared), bit == cleared_bit);
        }
    }
}
