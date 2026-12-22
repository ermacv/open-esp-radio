use super::*;
use crate::radio::ieee80211::registers::HostWords;

fn selector(raw: u8) -> MacPartialRuPowerSelector {
    MacPartialRuPowerSelector::from_trigger_encoding(raw).expect("an admitted selector")
}

fn packed<const WORD: usize, const LANE: usize>() -> PartialRuPowerSlot {
    PartialRuPowerSlot::Packed {
        word: oer_portable_values_bounded::Index::constant::<WORD>(),
        lane: oer_portable_values_bounded::Index::constant::<LANE>(),
    }
}

/// The table is asked once for each entry, in their order, and holds both
/// bytes of each answer at it.
#[test]
fn a_queried_table_holds_each_entrys_answer() {
    use crate::radio::ieee80211::init::{MacTxPowerSource, query_tx_power_table};
    struct Numbered(i8);
    impl MacTxPowerSource for Numbered {
        fn mac_tx_power_pair(&mut self, entry: MacTxPowerEntry) -> MacTxPowerPair {
            assert_eq!(entry.index().get(), usize::from(self.0.unsigned_abs()));
            self.0 += 1;
            MacTxPowerPair {
                primary: self.0,
                alternate: -self.0,
            }
        }
    }
    let mut source = Numbered(0);
    let table = query_tx_power_table(&mut source);
    assert_eq!(
        usize::from(source.0.unsigned_abs()),
        MAC_TX_POWER_ENTRY_COUNT
    );
    for (entry, number) in MacTxPowerEntry::every().into_iter().zip(1_i8..) {
        assert_eq!(
            table.at(entry),
            MacTxPowerPair {
                primary: number,
                alternate: -number,
            }
        );
    }
}

/// Each format's rate has its own entry, whatever its five-bit code is: HT
/// MCS 7's is one with either guard interval, and no rate past the DSSS and
/// CCK ones has an entry of theirs.
#[test]
fn a_rate_reads_its_own_entry_and_not_its_codes() {
    use crate::radio::ieee80211::registers::{
        FecCoding, GuardInterval, HtChannelWidth, MacDsssPreamble, MacHeDcm, MacHeMcs, MacHeRate,
        MacHtMcs, MacHtRate, MacLegacyRate,
    };
    let table = MacTxPowerTable::new(core::array::from_fn(|at| MacTxPowerPair {
        primary: at as i8,
        alternate: -(at as i8),
    }));
    let ht = |mcs, guard_interval| {
        let rate = MacHtRate {
            mcs,
            guard_interval,
            channel_width: HtChannelWidth::Mhz20,
        };
        table.at(rate.power_entry()).primary
    };
    let he = |mcs| {
        let rate = MacHeRate {
            mcs,
            guard_interval_and_ltf: crate::types::MacHeGiLtf::TwoLtf800ns,
            fec_coding: FecCoding::Bcc,
            dcm: MacHeDcm::Off,
        };
        table.at(rate.power_entry()).primary
    };
    let legacy = |rate: MacLegacyRate| table.at(rate.power_entry());
    for guard_interval in [GuardInterval::Normal, GuardInterval::Short] {
        assert_eq!(ht(MacHtMcs::Mcs0, guard_interval), 16);
        assert_eq!(ht(MacHtMcs::Mcs5, guard_interval), 21);
        assert_eq!(ht(MacHtMcs::Mcs6, guard_interval), 22);
        assert_eq!(ht(MacHtMcs::Mcs7, guard_interval), 23);
    }
    assert_eq!(he(MacHeMcs::Mcs0), 16);
    assert_eq!(he(MacHeMcs::Mcs6), 22);
    assert_eq!(he(MacHeMcs::Mcs9), 25);
    // Every non-HT rate's entry is at its code.
    for code in 0..32 {
        let code = oer_portable_values_bounded::bits::U32::<5>::new(code).expect("five bits");
        if let Some(rate) = MacLegacyRate::from_code(code) {
            assert_eq!(u32::from(legacy(rate).primary.unsigned_abs()), code.get());
        }
    }
    assert_eq!(legacy(MacLegacyRate::Dsss1M).primary, 0);
    assert_eq!(
        legacy(MacLegacyRate::Cck11M(MacDsssPreamble::Short)).primary,
        7
    );
    assert_eq!(
        legacy(MacLegacyRate::Ofdm9M),
        MacTxPowerPair {
            primary: 15,
            alternate: -15
        }
    );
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
