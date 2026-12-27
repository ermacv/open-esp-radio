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
        .registers
        .power_interrupts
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
        owners
            .registers
            .power_interrupts
            .mask_all_power_interrupts();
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
        .registers
        .power_interrupts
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
        let snapshot = owners.registers.power_interrupts.power_interrupt_status();
        assert!(snapshot.observation().is_empty());
        owners
            .registers
            .power_interrupts
            .acknowledge_power_interrupts(snapshot);
    }
    // The empty acknowledgements store zero over the zero clear words.
    assert!(before.changes(&after).is_empty());
}

#[test]
fn a_full_status_reads_every_cause() {
    let mut words = HostWords::filled(u32::MAX);
    let owners = words.owners();
    use super::MacPowerInterruptCause;
    let power = owners
        .registers
        .power_interrupts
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
