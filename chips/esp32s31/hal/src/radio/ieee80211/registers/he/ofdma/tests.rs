use super::*;

#[test]
fn traffic_identifier_limits_expose_semantic_membership() {
    let tids: [MacHeTid; MacHeTid::COUNT] =
        core::array::from_fn(|value| MacHeTid::new(value as u8).unwrap());

    assert!(MacHeTbTidLimit::One.contains(tids[0]));
    assert!(!MacHeTbTidLimit::One.contains(tids[1]));
    assert!(MacHeTbTidLimit::Two.contains(tids[0]));
    assert!(MacHeTbTidLimit::Two.contains(tids[7]));
    assert!(!MacHeTbTidLimit::Two.contains(tids[5]));
    assert!(MacHeTbTidLimit::Three.contains(tids[0]));
    assert!(MacHeTbTidLimit::Three.contains(tids[5]));
    assert!(MacHeTbTidLimit::Three.contains(tids[7]));
    assert!(MacHeTbTidLimit::Four.contains(tids[1]));
    assert_eq!(MacHeTid::new(8), None);
    assert_eq!(MacHeTid::new(u8::MAX), None);
    assert_eq!(MacHeTbTidLimit::default(), MacHeTbTidLimit::Three);
}

#[test]
fn default_trigger_link_ranges_partition_all_120_entries() {
    let expected = [(32, 32), (64, 32), (0, 32), (96, 24)];
    let mut seen = [false; 120];
    for (queue, (first, capacity)) in expected.into_iter().enumerate() {
        let reservation = MacHeTbLinkReservation::for_queue(
            MacHeTbTidLimit::Three,
            Index::new(queue).unwrap(),
            capacity,
        )
        .unwrap();
        assert_eq!(reservation.first(), first);
        assert_eq!(reservation.count(), capacity);
        for position in 0..capacity {
            let index = reservation.index(position).unwrap().get();
            assert!(!seen[index]);
            seen[index] = true;
            assert_eq!(
                reservation.next(position).unwrap(),
                if position + 1 == capacity {
                    MacHeTbNextLink::End
                } else {
                    MacHeTbNextLink::Link(MacHeTbLink::new(index + 1).unwrap())
                }
            );
        }
    }
    assert!(seen.into_iter().all(core::convert::identity));
}

/// Each multi-TID range takes its capacity and refuses one entry more:
/// the last range's 24 ends at the table's 120th entry.
#[test]
fn each_default_trigger_link_range_refuses_one_more_than_its_capacity() {
    for (queue, capacity) in [32, 32, 32, 24].into_iter().enumerate() {
        let queue = Index::new(queue).unwrap();
        assert!(
            MacHeTbLinkReservation::for_queue(MacHeTbTidLimit::Three, queue, capacity).is_some()
        );
        assert_eq!(
            MacHeTbLinkReservation::for_queue(MacHeTbTidLimit::Three, queue, capacity + 1),
            None
        );
    }
}

#[test]
fn single_tid_trigger_link_ranges_match_the_blob_tables() {
    let expected = [(64, 18), (82, 18), (0, 64), (100, 18)];
    for (queue, (first, capacity)) in expected.into_iter().enumerate() {
        let reservation = MacHeTbLinkReservation::for_queue(
            MacHeTbTidLimit::One,
            Index::new(queue).unwrap(),
            capacity,
        )
        .unwrap();
        assert_eq!(reservation.first(), first);
        assert_eq!(reservation.count(), capacity);
        assert!(
            MacHeTbLinkReservation::for_queue(
                MacHeTbTidLimit::One,
                Index::new(queue).unwrap(),
                capacity + 1
            )
            .is_none()
        );
    }
}

use crate::radio::ieee80211::registers::{HostWords, element};

fn reservation() -> MacHeTbLinkReservation {
    MacHeTbLinkReservation::for_queue(MacHeTbTidLimit::Three, Index::constant::<1>(), 3)
        .expect("a queue-one range")
}

#[test]
fn a_trigger_queue_links_its_lengths_and_publishes_validity_last() {
    let mut words = HostWords::filled(0);
    let mut owners = words.owners();
    let tid = MacHeTid::new(5).expect("a TID");
    let snapshot = owners
        .registers
        .prepare_he_trigger_based_queue(
            MacHeTbTidLimit::Three,
            reservation(),
            tid,
            &lengths([100, 200, 300]),
            0x1234,
        )
        .expect("an eligible queue");
    assert_eq!(
        snapshot,
        MacHeTriggerTxQueueSnapshot {
            logical_queue: 1,
            tid: 5,
            trigger_based_enabled: true,
            mu_edca_timer_select: 1,
            mu_edca_timer_enabled: true,
            first_link: 64,
            first_mpdu_length: 100,
            first_next_link: 65,
            tail_link: 66,
            programmed_msdu_bytes: 0x1234,
            queued_msdu_bytes: 0x1234,
            queue_valid: true,
        }
    );
    let registers = &owners.registers;
    let second = registers.he_tx_mpdu_length_link(65).expect("an entry");
    assert_eq!((second.mpdu_length, second.next_link), (200, 66));
    let last = registers.he_tx_mpdu_length_link(66).expect("an entry");
    assert_eq!(
        (last.mpdu_length, last.next_link),
        (
            300,
            u8::try_from(
                oer_chips_esp32s31_pac::wifi_mac::he_scratch::NextLink::End
                    .bits()
                    .get()
            )
            .expect("a seven-bit link")
        )
    );
    // Logical queue one is CONF1 element six.
    let conf1 = registers
        .mac
        .wifi_mac_he_init_suffix
        .read_queue_control(element(6));
    assert!(conf1.trigger_based_enable());
    assert_eq!(conf1.minimum_tx_power().get(), 0);

    owners.registers.clear_he_trigger_based_queue(reservation());
    assert!(
        !owners
            .registers
            .he_trigger_based_queue_snapshot(reservation())
            .trigger_based_enabled
    );
}

#[test]
fn the_queue_control_store_keeps_only_the_translation_bit() {
    let mut words = HostWords::filled(u32::MAX);
    let mut owners = words.owners();
    owners
        .registers
        .prepare_he_trigger_based_queue(
            MacHeTbTidLimit::Three,
            reservation(),
            MacHeTid::new(0).expect("a TID"),
            &lengths([1, 2, 3]),
            0,
        )
        .expect("an eligible queue");
    let conf1 = owners
        .registers
        .mac
        .wifi_mac_he_init_suffix
        .read_queue_control(element(6));
    assert!(conf1.qos_null_to_translated_bss());
    assert_eq!(conf1.low_cleared_by_tb_setup().get(), 0);
    assert_eq!(conf1.high_cleared_by_tb_setup().get(), 0);
    assert_eq!(conf1.minimum_tx_power().get(), 0);
    assert_eq!(conf1.tid().get(), 0);
}

#[test]
fn an_invalid_request_writes_nothing() {
    let before = HostWords::filled(0);
    let mut after = before.clone();
    let mut owners = after.owners();
    let ineligible = MacHeTid::new(1).expect("a TID");
    assert_eq!(
        owners.registers.prepare_he_trigger_based_queue(
            MacHeTbTidLimit::Three,
            reservation(),
            ineligible,
            &lengths([1, 2, 3]),
            0,
        ),
        Err(MacHeTbProgramError::TidNotEligible)
    );
    let eligible = MacHeTid::new(0).expect("a TID");
    let two = lengths([1, 2]);
    let three = lengths([1, 2, 3]);
    for (lengths, bytes, error) in [
        (&two[..], 0, MacHeTbProgramError::LengthCountMismatch),
        (
            &three[..],
            0x10_0000,
            MacHeTbProgramError::QueuedBytesTooLarge,
        ),
    ] {
        assert_eq!(
            owners.registers.prepare_he_trigger_based_queue(
                MacHeTbTidLimit::Three,
                reservation(),
                eligible,
                lengths,
                bytes,
            ),
            Err(error)
        );
    }
    assert!(before.changes(&after).is_empty());
}

#[test]
fn a_tid_bit_and_the_obss_disable_are_published() {
    let mut words = HostWords::filled(0);
    let mut owners = words.owners();
    owners.registers.set_he_trigger_based_tid_enabled(
        MacHeTid::new(6).expect("a TID"),
        crate::types::MacHeTriggerBasedTid::Enabled,
    );
    let snapshot = he_buffer_status_snapshot(&owners.registers);
    assert_eq!(
        snapshot.trigger_based_tid_enabled,
        [false, false, false, false, false, false, true, false]
    );
    owners.registers.disable_he_obss_narrow_band_ru();
    let obss = &owners.registers.mac.wifi_mac_he_obss_narrow_band_ru;
    assert_eq!(obss.read_disable_bitmap().value().get(), 0x000f_ffff);
    let control = obss.read_he_obss_narrow_band_ru_control();
    assert_eq!(control.class_disable().get(), 0x1f);
    assert_eq!(
        control.global_disable(),
        oer_chips_esp32s31_pac::wifi_mac::he_obss_narrow_band_ru_control::GlobalDisable::Disabled
    );
}

// Reads of what the writers left, from the register image: the HAL keeps
// no read of what it wrote.

/// One non-latched view of all hardware-visible HE Buffer Status Reports.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct MacHeBufferStatusSnapshot {
    hardware: [u32; MacHeTid::COUNT],
    software: [u32; MacHeTid::COUNT],
    valid: [bool; MacHeTid::COUNT],
    trigger_based_tid_enabled: [bool; MacHeTid::COUNT],
    ac_empty_software_tid: u8,
    ac_empty_uses_software_tid: bool,
    basic_special_bsr_sequence: bool,
    tid_limit_zero_bsr_sequence: bool,
}

/// Read all eight interleaved hardware/software BSR values and control.
///
/// SOURCE: complete pinned `libpp.a[hal_debug.o]`
/// `dbg_read_bsr_info` and `libpp.a[hal_mac_ctl.o]`
/// `hal_he_get_hw_txq_bsr`.
fn he_buffer_status_snapshot<M: MacPlacement>(
    registers: &WifiRadioRegisters<M>,
) -> MacHeBufferStatusSnapshot {
    let registers = &registers.mac.wifi_mac_he_buffer_status;
    let mut hardware = [0_u32; MacHeTid::COUNT];
    let mut software = [0_u32; MacHeTid::COUNT];
    for tid in 0..MacHeTid::COUNT {
        hardware[tid] = registers.read_hardware_bsr(element(tid)).value().get();
        software[tid] = registers.read_software_bsr(element(tid)).value().get();
    }
    let control = registers.read_he_buffer_status_control();

    MacHeBufferStatusSnapshot {
        hardware,
        software,
        valid: [
            control.valid_0(),
            control.valid_1(),
            control.valid_2(),
            control.valid_3(),
            control.valid_4(),
            control.valid_5(),
            control.valid_6(),
            control.valid_7(),
        ],
        trigger_based_tid_enabled: [
            (control.trigger_based_tid_0_enabled() == crate::types::MacHeTriggerBasedTid::Enabled),
            (control.trigger_based_tid_1_enabled() == crate::types::MacHeTriggerBasedTid::Enabled),
            (control.trigger_based_tid_2_enabled() == crate::types::MacHeTriggerBasedTid::Enabled),
            (control.trigger_based_tid_3_enabled() == crate::types::MacHeTriggerBasedTid::Enabled),
            (control.trigger_based_tid_4_enabled() == crate::types::MacHeTriggerBasedTid::Enabled),
            (control.trigger_based_tid_5_enabled() == crate::types::MacHeTriggerBasedTid::Enabled),
            (control.trigger_based_tid_6_enabled() == crate::types::MacHeTriggerBasedTid::Enabled),
            (control.trigger_based_tid_7_enabled() == crate::types::MacHeTriggerBasedTid::Enabled),
        ],
        ac_empty_software_tid: control.ac_empty_software_tid().to_u8(),
        ac_empty_uses_software_tid: control.ac_empty_use_software_tid(),
        basic_special_bsr_sequence: control.basic_special_bsr_sequence(),
        tid_limit_zero_bsr_sequence: control.tid_limit_zero_bsr_sequence(),
    }
}

fn lengths<const N: usize>(values: [u16; N]) -> [MacHeMpduLength; N] {
    values.map(|value| MacHeMpduLength::new(value).expect("a link entry's length"))
}

#[test]
fn an_mpdu_length_is_non_zero_and_fits_its_fourteen_bits() {
    assert_eq!(MacHeMpduLength::new(0), None);
    assert_eq!(MacHeMpduLength::new(0x4000), None);
    assert_eq!(
        MacHeMpduLength::new(0x3fff).map(|length| length.field().get()),
        Some(0x3fff)
    );
    assert_eq!(
        MacHeMpduLength::new(1).map(|length| length.field().get()),
        Some(1)
    );
}

#[test]
fn a_tid_holds_the_eight_values_of_its_field() {
    for value in 0..8 {
        assert_eq!(MacHeTid::new(value).map(MacHeTid::value), Some(value));
    }
    assert_eq!(MacHeTid::new(8), None);
}

/// Logical queue `q` lives in physical bank `3 - q`: each queue's
/// reservation publishes its tail in its own bank and no other.
#[test]
fn each_ordinary_queues_reservation_uses_the_bank_of_its_queue() {
    for (queue, bank) in [(0, 3), (1, 2), (2, 1), (3, 0)] {
        let reservation = MacHeTbLinkReservation::for_queue(
            MacHeTbTidLimit::Three,
            Index::new(queue).unwrap(),
            1,
        )
        .unwrap();
        assert_eq!(
            super::reservation_bank(reservation).get(),
            bank,
            "queue {queue}"
        );
    }
}
