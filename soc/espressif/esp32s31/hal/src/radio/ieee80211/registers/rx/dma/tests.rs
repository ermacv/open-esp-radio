//! The RX walker's register operations over host memory: what each writes
//! and what it keeps.

use crate::radio::ieee80211::registers::HostWords;

/// A memory pattern with every opaque field set, so a kept bit shows.
const FILL: u32 = 0xa5a5_a5a5;

#[test]
fn the_buffer_prefix_publishes_its_geometry_and_the_window_prefix_only() {
    let before = HostWords::filled(FILL);
    let mut after = before.clone();
    {
        let mut owners = after.owners();
        owners.rx_dma.initialize_mac_rx_buffer_prefix();
        let dma = &owners.rx_dma.dma;
        assert_eq!(
            dma.read_rx_descriptor_upper_limit().offset().get(),
            0x0007_ffff,
            "the last offset of the 512 KiB of SRAM"
        );
        assert_eq!(dma.read_rx_descriptor_lower_limit().offset().get(), 4);
        assert_eq!(dma.read_word_007c_opaque().rx_control_buffer_offset(), 0);
        assert_eq!(
            dma.read_word_007c_opaque().bit_28_opaque(),
            FILL & (1 << 28) != 0,
            "bit 28 kept"
        );
        assert_eq!(
            dma.read_rx_descriptor_high_window().address_high().get(),
            0x2f0
        );
    }
    // Four words change, all in the walker's part, and its control and
    // descriptor words keep their value.
    let changes = before.changes(&after);
    assert_eq!(changes.len(), 4);
    assert!(changes.iter().all(|(part, _, _)| *part == "rx_dma"));
}

#[test]
fn the_descriptor_base_takes_the_typed_reference_whole() {
    let mut words = HostWords::filled(FILL);
    let mut owners = words.owners();
    let head = oer_portable_memory_dma::DmaRef::model(0x2f00_1240);
    owners.rx_dma.write_mac_rx_descriptor_base(head);
    assert_eq!(
        owners.rx_dma.dma.read_rx_descriptor_base().address(),
        head.address().get()
    );
}

#[test]
fn the_doorbell_sets_only_its_request_and_reads_back_pending() {
    let mut words = HostWords::filled(0);
    let mut owners = words.owners();
    assert!(!owners.rx_dma.mac_rx_reload_pending());
    owners.rx_dma.request_mac_rx_descriptor_reload();
    // Host memory does not clear the doorbell as the hardware does.
    assert!(owners.rx_dma.mac_rx_reload_pending());
    let control = owners.rx_dma.dma.read_rx_control();
    assert_eq!(
        control.walker_enable(),
        oer_ip_espressif_wifi_mac_block::registers::rx_control::WalkerEnable::Disabled
    );
    assert!(!control.timestamp_use_tsf());
    assert_eq!(control.beacon_memory_address_map(), 0);
    assert_eq!(control.bits_10_16_opaque().get(), 0);
    assert!(!control.abort_frames_from_trans_bssid());
    assert_eq!(control.bits_18_26_opaque().get(), 0);
}

#[test]
fn the_walker_enable_edges_keep_every_other_control_bit() {
    let before = HostWords::filled(0);
    let mut after = before.clone();
    {
        let mut owners = after.owners();
        owners.rx_dma.publish_mac_rx_walker_enable();
        owners.rx_dma.enable_mac_rx_hw_beacon_reload();
    }
    let control = after.owners().rx_dma.dma.read_rx_control();
    assert!(
        (control.walker_enable()
            == oer_ip_espressif_wifi_mac_block::registers::rx_control::WalkerEnable::Enabled)
            && control.rxbuf_reload_use_hw_beacon_enable()
    );
    assert!(!control.append_descriptor_reload());
    assert_eq!(before.changes(&after).len(), 1);

    let mut owners = after.owners();
    owners.rx_dma.clear_mac_rx_walker_enable();
    let control = owners.rx_dma.dma.read_rx_control();
    assert!(
        !(control.walker_enable()
            == oer_ip_espressif_wifi_mac_block::registers::rx_control::WalkerEnable::Enabled)
            && control.rxbuf_reload_use_hw_beacon_enable()
    );
}

#[test]
fn the_next_descriptor_observation_keeps_the_complete_word_zero_predicate() {
    let mut words = HostWords::filled(0);
    let owners = words.owners();
    let next = owners.rx_dma.mac_rx_next_descriptor();
    assert!(next.is_zero() && !next.has_unknown_upper_state());

    let mut words = HostWords::filled(u32::MAX);
    let owners = words.owners();
    let next = owners.rx_dma.mac_rx_next_descriptor();
    assert!(!next.is_zero() && next.has_unknown_upper_state());
    assert_eq!(next.address_low(), 0x000f_ffff);
    assert_eq!(owners.rx_dma.mac_rx_last_descriptor_low(), 0x000f_ffff);

    // Either part alone is not zero.
    for (word, upper) in [(0x000f_ffff, false), (0xfff0_0000, true)] {
        let mut words = HostWords::filled(word);
        let next = words.owners().rx_dma.mac_rx_next_descriptor();
        assert!(!next.is_zero(), "{word:#x}");
        assert_eq!(next.has_unknown_upper_state(), upper, "{word:#x}");
    }
}
