//! The operations of the MAC's bank in the modem's power block, over the journal of register accesses.

use oer_ip_espressif_modem_pwr_block::registers::{clear, enable, raw};
use oer_portable_machine_model::offset;

use crate::radio::ieee80211::registers::over::Registers;

#[test]
fn the_power_bank_enables_the_station_tbtt_alone() {
    let words = Registers::filled(0);
    words
        .owners()
        .power_interrupts
        .enable_station_tbtt_interrupt();
    assert_eq!(words.changes(), [("modem_pwr", enable::OFFSET, 1 << 3)]);
}

#[test]
fn masking_the_power_bank_writes_the_zero_enable_and_clears_nothing() {
    let words = Registers::filled(u32::MAX);
    {
        let mut registers = words.owners();
        registers.power_interrupts.mask_all_power_interrupts();
    }
    // Its enable word, now zero; no clear word is stored.
    assert_eq!(words.changes(), [("modem_pwr", enable::OFFSET, 0)]);
}

/// What stands in RAW is stored into the clear word, no lane more; STATUS,
/// which a mask empties, is not asked.
#[test]
fn clearing_power_masks_the_bank_and_acknowledges_what_stands_in_raw() {
    const STANDING: u32 = 0x0002_0018;
    let words = Registers::filled(0)
        .with_power(offset!(enable::OFFSET), u32::MAX)
        .with_power(offset!(raw::OFFSET), STANDING);
    words
        .owners()
        .power_interrupts
        .clear_standing_power_interrupts();
    let mut changes = words.changes();
    changes.sort_unstable();
    let mut expected = [
        ("modem_pwr", enable::OFFSET, 0),
        ("modem_pwr", clear::OFFSET, STANDING),
    ];
    expected.sort_unstable();
    assert_eq!(changes, expected);
}

#[test]
fn an_empty_sample_acknowledges_nothing() {
    let words = Registers::filled(0);
    {
        let mut registers = words.owners();
        let snapshot = registers.power_interrupts.power_interrupt_status();
        assert!(snapshot.observation().is_empty());
        registers
            .power_interrupts
            .acknowledge_power_interrupts(snapshot);
    }
    // The empty acknowledgements store zero over the zero clear words.
    assert!(words.changes().is_empty());
}

#[test]
fn a_full_status_reads_every_cause() {
    let words = Registers::filled(u32::MAX);
    let registers = words.owners();
    use super::MacPowerInterruptCause;
    let power = registers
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
