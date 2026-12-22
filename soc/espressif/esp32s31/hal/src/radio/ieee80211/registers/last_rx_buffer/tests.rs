//! The last-RX-buffer table initialization over host memory.

use crate::radio::ieee80211::registers::HostWords;

#[test]
fn the_table_takes_every_vendor_word_then_its_enable_edges() {
    let before = HostWords::filled(0);
    let mut memory = before.clone();
    memory.owners().registers.initialize_mac_last_rx_buffer();

    // Eighteen table words, the table control word and the CSI control word.
    let changes = before.changes(&memory);
    let table = changes
        .iter()
        .filter(|(part, _, _)| *part == "wifi_mac_last_rx_buffer")
        .count();
    assert_eq!(table, 19);
    assert_eq!(changes.len(), 20);
    // The whole-word parameter images land whole, undeclared bits included.
    let mut images: std::vec::Vec<u32> = changes
        .iter()
        .filter(|(part, _, _)| *part == "wifi_mac_last_rx_buffer")
        .map(|(_, _, value)| *value)
        .collect();
    images.sort_unstable();
    for image in [
        0x0000_ffff,
        0xffff_ffff,
        0x0000_00ff,
        0x0002_3011,
        0x4300_4400,
    ] {
        assert!(images.contains(&image), "{image:08x} in {images:08x?}");
    }

    let owners = memory.owners();
    let mac = &owners.registers.mac;
    let control = mac.wifi_mac_last_rx_buffer.read_last_rx_buffer_control();
    assert_eq!(control.bits_8_13_opaque().get(), 0x3f);
    assert_eq!(control.bits_1_6_opaque().get(), 0x3f);
    assert!(
        mac.wifi_mac_rx_csi_control
            .read_rx_csi_control()
            .bit_27_opaque()
    );
}

/// Each entry's whole-word step stores into that entry's `ENTRY_PARAMETER_B`:
/// the word the step changes is the one the entry's field store changes.
#[test]
fn each_whole_word_step_stores_its_own_entry_s_word() {
    use super::{WholeWordStep, whole_word_step};
    use crate::radio::ieee80211::registers::element;
    let steps = [
        (0, WholeWordStep::B0),
        (1, WholeWordStep::B1),
        (2, WholeWordStep::B2),
        (3, WholeWordStep::B3),
        (4, WholeWordStep::B4),
    ];
    for (entry, step) in steps {
        let before = HostWords::filled(0);
        let mut stepped = before.clone();
        whole_word_step(
            &mut stepped.owners().registers.mac.wifi_mac_last_rx_buffer,
            step,
        );
        let mut field = before.clone();
        field
            .owners()
            .registers
            .mac
            .wifi_mac_last_rx_buffer
            .write_entry_parameter_b(element::<6>(entry), |w| {
                w.set_bits_0_11_opaque(oer_portable_values_bounded::bits::U32::constant::<1>());
            });
        let word = |after: &HostWords| {
            let changes = before.changes(after);
            assert_eq!(changes.len(), 1, "entry {entry}: {changes:?}");
            (changes[0].0, changes[0].1)
        };
        assert_eq!(word(&stepped), word(&field), "entry {entry}");
    }
}
