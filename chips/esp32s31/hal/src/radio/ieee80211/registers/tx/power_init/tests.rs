use super::*;
use crate::radio::ieee80211::registers::HostWords;

fn selector(raw: u8) -> MacPartialRuPowerSelector {
    MacPartialRuPowerSelector::from_trigger_encoding(raw).expect("an admitted selector")
}

fn packed<const WORD: usize, const LANE: usize>() -> PartialRuPowerSlot {
    PartialRuPowerSlot::Packed {
        word: oer_portable_bounded::Index::constant::<WORD>(),
        lane: oer_portable_bounded::Index::constant::<LANE>(),
    }
}

#[test]
fn table_retains_both_bytes_and_vendor_rate_remap() {
    let entries = core::array::from_fn(|rate| MacTxPowerPair {
        primary: rate as i8,
        alternate: -(rate as i8),
    });
    let table = MacTxPowerTable::new(entries);
    let code = |value: u32| oer_portable_bounded::bits::U32::<5>::new(value).expect("a code");
    assert_eq!(
        table.at(code(25)),
        MacTxPowerPair {
            primary: 25,
            alternate: -25
        }
    );
    assert_eq!(table.at(code(26)).primary, 16);
    assert_eq!(table.at(code(31)).primary, 21);
    assert_eq!(table.at(code(0)).primary, 0);
    assert_eq!(table.primary::<25>(), 25);
    assert_eq!(table.primary::<26>(), 16);
    assert_eq!(table.primary::<52>(), 42);
}

#[test]
fn tb_ru_delta_matches_unsigned_blob_clamp() {
    assert_eq!(relative_index(3, 10), 0);
    assert_eq!(relative_index(10, 10), 0);
    assert_eq!(relative_index(21, 10), 11);
    // The vendor's byte: the field's cut keeps its low six bits (54).
    assert_eq!(relative_index(0x80, 10), 118);
}

#[test]
fn partial_ru_power_selector_matches_complete_hal_jump_tables() {
    let expected = [0, 1, 2, 3, 4, 5, 6, 7, 8, 37, 38, 39, 40, 53, 54, 61];
    let mut admitted = [0_u8; 16];
    let mut count = 0;
    for raw in 0..=u8::MAX {
        if let Some(selector) = MacPartialRuPowerSelector::from_trigger_encoding(raw) {
            admitted[count] = selector.trigger_encoding();
            count += 1;
        }
    }
    assert_eq!(count, expected.len());
    assert_eq!(admitted, expected);
    let slots = [
        packed::<0, 0>(),
        packed::<0, 1>(),
        packed::<0, 2>(),
        packed::<0, 3>(),
        packed::<0, 4>(),
        packed::<1, 0>(),
        packed::<1, 1>(),
        packed::<1, 2>(),
        packed::<1, 3>(),
        packed::<1, 4>(),
        packed::<2, 0>(),
        packed::<2, 1>(),
        packed::<2, 2>(),
        packed::<2, 3>(),
        packed::<2, 4>(),
        PartialRuPowerSlot::Tail,
    ];
    assert_eq!(
        expected.map(|raw| partial_ru_power_slot(selector(raw))),
        slots
    );
    assert!(MacPartialRuPowerSelector::from_trigger_encoding(62).is_none());
}

#[test]
fn runtime_power_index_is_bounded_to_six_bits() {
    assert_eq!(MacTxPowerIndex::new(0).map(MacTxPowerIndex::value), Some(0));
    assert_eq!(
        MacTxPowerIndex::new(63).map(MacTxPowerIndex::value),
        Some(63)
    );
    assert!(MacTxPowerIndex::new(64).is_none());
}

#[test]
fn partial_ru_power_round_trips_and_keeps_adjacent_lanes() {
    let before = HostWords::filled(0);
    let mut memory = before.clone();
    {
        let mut owners = memory.owners();
        let registers = &mut owners.registers;
        for (raw, power) in [(0, 1), (8, 2), (37, 3), (54, 4), (61, 5)] {
            registers.set_partial_ru_max_tx_power(
                selector(raw),
                MacTxPowerIndex::new(power).expect("a six-bit index"),
            );
        }
        for (raw, power) in [(0, 1), (1, 0), (8, 2), (37, 3), (54, 4), (61, 5)] {
            assert_eq!(
                partial_ru_max_tx_power(registers, selector(raw)).value(),
                power
            );
        }
    }
    // Three packed words and the tail word, nothing else.
    let changes = before.changes(&memory);
    assert_eq!(changes.len(), 4);
    assert!(
        changes
            .iter()
            .all(|(part, _, _)| *part == "wifi_mac_tx_power_init")
    );
}

#[test]
fn cold_power_publication_fills_every_table_from_the_rate_powers() {
    let entries = core::array::from_fn(|rate| MacTxPowerPair {
        primary: 20 + rate as i8,
        alternate: 0,
    });
    let table = MacTxPowerTable::new(entries);
    let before = HostWords::filled(0);
    let mut memory = before.clone();
    memory.owners().registers.initialize_mac_tx_power(&table);

    let owners = memory.owners();
    let init = &owners.registers.mac.wifi_mac_tx_power_init;
    let tb0 = init.read_tb_power(element::<3>(0));
    assert_eq!(
        [tb0.power_0(), tb0.power_1(), tb0.power_2(), tb0.power_3()].map(|v| v.get()),
        [36, 37, 38, 39]
    );
    let tb2 = init.read_tb_power(element::<3>(2));
    assert_eq!(
        [
            tb2.power_0().get(),
            tb2.power_1().get(),
            tb2.power_2().get()
        ],
        [44, 45, 0]
    );
    let tb1 = init.read_tb_power(element::<3>(1));
    assert_eq!(
        [tb1.power_0(), tb1.power_1(), tb1.power_2(), tb1.power_3()].map(|v| v.get()),
        [40, 41, 42, 43]
    );
    // SOURCE: BLOB_LIBPP_HAL_TX_POWER_INIT, `hal_init_imrsp_power`: each
    // word's format, encoded rate and the power of the rate it looks up
    // (rates 0, 0, 5, 11, 10, 9, 16, 17, 18, 18; the power is 20 + rate).
    let rows: [(u32, u32, u32); 10] = [
        (0, 0x00, 20),
        (0, 0x01, 20),
        (0, 0x05, 25),
        (0, 0x0b, 31),
        (0, 0x0a, 30),
        (0, 0x09, 29),
        (2, 0x10, 36),
        (2, 0x11, 37),
        (2, 0x12, 38),
        (2, 0x12, 38),
    ];
    for (word, row) in rows.into_iter().enumerate() {
        let response = init.read_immediate_response(element::<10>(word));
        assert_eq!(
            (
                response.sig_mode().get(),
                response.rate_index().get(),
                response.power_index().get()
            ),
            row,
            "immediate-response word {word}"
        );
    }
    // Rate 16's primary is 36: deltas 26, 29 and 32, the tail keeps 36.
    let ru1 = init.read_tb_ru_power(element::<3>(1));
    assert_eq!((ru1.power_3().get(), ru1.power_4().get()), (26, 29));
    let ru2 = init.read_tb_ru_power(element::<3>(2));
    assert_eq!((ru2.power_2().get(), ru2.power_3().get()), (29, 32));
    assert_eq!(init.read_tb_ru_power_tail().power_index().get(), 36);
    // Three TB words, ten response words, three RU words and the tail.
    assert_eq!(before.changes(&memory).len(), 17);
}

/// The RU power a lane holds, read back from its register image.
fn partial_ru_max_tx_power<M: MacPlacement>(
    registers: &WifiRadioRegisters<M>,
    selector: MacPartialRuPowerSelector,
) -> MacTxPowerIndex {
    let init = &registers.mac.wifi_mac_tx_power_init;
    let value = match partial_ru_power_slot(selector) {
        PartialRuPowerSlot::Packed { word, lane } => {
            let register = init.read_tb_ru_power(word);
            match lane.get() {
                0 => register.power_0(),
                1 => register.power_1(),
                2 => register.power_2(),
                3 => register.power_3(),
                _ => register.power_4(),
            }
        }
        PartialRuPowerSlot::Tail => init.read_tb_ru_power_tail().power_index(),
    };
    // Every field read above is exactly six bits wide.
    MacTxPowerIndex(value)
}
