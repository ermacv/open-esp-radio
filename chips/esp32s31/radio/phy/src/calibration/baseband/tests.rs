use super::{
    PHY_TX_CFR_ENTRY_COUNT, PhyGainMemoryEntry, PhyRxGainBank, PhyRxGainMemoryParameters,
    PhyTxCfrAction, PhyTxCfrBindingError, PhyTxCfrCompletion, PhyTxCfrEntry, PhyTxCfrMmioBinding,
    PhyTxCfrOutcome, PhyTxCfrTransition, PhyTxCfrTransitionError,
    phy_generated_rx_gain_memory_entry,
};

#[test]
fn rx_gain_generator_reproduces_both_cold_parent_tables() {
    let wifi = *crate::rx::gain::generated_table(PhyRxGainBank::Wifi);
    assert_eq!(wifi.last_index, 71);
    assert_eq!(wifi.words[0], 0x0004_0003);
    assert_eq!(wifi.words[70], 0x0007_f3c4);
    assert_eq!(wifi.words[71], 0x0007_f3c5);
    assert_ne!(wifi.words[70], 0);
    assert_ne!(wifi.words[71], 0);
    assert_eq!(wifi.words[72], 0);

    let shared = *crate::rx::gain::generated_table(PhyRxGainBank::Shared);
    assert_eq!(shared.last_index, 75);
    assert_eq!(shared.words[0], 0x0004_0000);
    assert_eq!(shared.words[74], 0x0007_f380);
    assert_eq!(shared.words[75], 0x0007_f381);
    assert_eq!(shared.words[76], 0);
}

#[test]
fn rx_gain_memory_entry_uses_only_copied_owner_state() {
    let mut wifi_index_dc = [[0_u16; 2]; 8];
    wifi_index_dc[0] = [3, 4];
    let tables = crate::rx::gain_calibration::PhyRxGainTables {
        wifi_index_dc,
        wifi_fine_dc: [[11, 22]; crate::rx::gain_calibration::FINE_CODES],
        shared_index_dc: [[0; 2]; 11],
    };
    let parameters = PhyRxGainMemoryParameters { wifi_auxiliary: 5 };
    let table = *crate::rx::gain::generated_table(PhyRxGainBank::Wifi);
    assert_eq!(
        phy_generated_rx_gain_memory_entry(
            &tables,
            parameters,
            PhyRxGainBank::Wifi,
            &table,
            super::PhyRxGainEntry::FIRST
        ),
        PhyGainMemoryEntry::generated_receive(0, [11, 22], [3, 4], 5, table.words[0], 7, 0xbf,)
    );
}

#[test]
fn transition_reproduces_all_32_reference_entries() {
    let mut transition = PhyTxCfrTransition::new();
    assert_eq!(transition.action(), PhyTxCfrAction::ReadStartIndex);
    transition
        .advance(PhyTxCfrCompletion::StartIndexRead { base_index: 0xfa })
        .unwrap();

    for index in 0..PHY_TX_CFR_ENTRY_COUNT {
        let expected = PhyTxCfrEntry {
            index,
            start_index: 0xfa,
            data: if index < 10 { 0xe13 } else { 0 },
        };
        assert_eq!(transition.action(), PhyTxCfrAction::ProgramEntry(expected));
        transition
            .advance(PhyTxCfrCompletion::EntryProgrammed(expected))
            .unwrap();
    }

    assert_eq!(
        transition.action(),
        PhyTxCfrAction::Complete(PhyTxCfrOutcome {
            entries_written: 32,
            start_index: 0xfa,
        })
    );
}

#[test]
fn memory_index_preserves_reference_byte_wrapping() {
    assert_eq!(
        PhyTxCfrEntry {
            index: 31,
            start_index: 0xfa,
            data: 0,
        }
        .memory_index(),
        0x19
    );
}

#[test]
fn transition_rejects_foreign_or_late_completions() {
    let mut transition = PhyTxCfrTransition::new();
    transition
        .advance(PhyTxCfrCompletion::StartIndexRead { base_index: 0x12 })
        .unwrap();
    assert_eq!(
        transition.advance(PhyTxCfrCompletion::EntryProgrammed(PhyTxCfrEntry {
            index: 1,
            start_index: 0x12,
            data: 0xe13,
        })),
        Err(PhyTxCfrTransitionError::WrongCompletion)
    );

    for index in 0..PHY_TX_CFR_ENTRY_COUNT {
        transition
            .advance(PhyTxCfrCompletion::EntryProgrammed(PhyTxCfrEntry {
                index,
                start_index: 0x12,
                data: if index < 10 { 0xe13 } else { 0 },
            }))
            .unwrap();
    }
    assert_eq!(
        transition.advance(PhyTxCfrCompletion::StartIndexRead { base_index: 0 }),
        Err(PhyTxCfrTransitionError::AlreadyComplete)
    );
}

#[test]
fn binding_rejects_terminal_action_and_preserves_identity() {
    let entry = PhyTxCfrEntry {
        index: 7,
        start_index: 3,
        data: 0xe13,
    };
    let binding = PhyTxCfrMmioBinding::new(PhyTxCfrAction::ProgramEntry(entry)).unwrap();
    assert_eq!(binding.action(), PhyTxCfrAction::ProgramEntry(entry));
    assert_eq!(
        PhyTxCfrMmioBinding::new(PhyTxCfrAction::Complete(PhyTxCfrOutcome {
            entries_written: 32,
            start_index: 3,
        })),
        Err(PhyTxCfrBindingError::TerminalAction)
    );
}

#[test]
fn every_generated_word_records_the_base_gain_it_came_from() {
    for bank in [PhyRxGainBank::Wifi, PhyRxGainBank::Shared] {
        let table = *crate::rx::gain::generated_table(bank);
        let mut entry = Some(super::PhyRxGainEntry::FIRST);
        while let Some(at) = entry
            && at.to_u8() <= table.last_index
        {
            let base = (at.read(&table.words) >> 12) as u16;
            let recorded = match at.read(&table.sources) {
                super::PhyRxGainSource::Wifi(source) => {
                    source.read(&super::PHY_RX_GAIN_BASE_BANK_0)
                }
                super::PhyRxGainSource::Shared(source) => {
                    source.read(&super::PHY_RX_GAIN_BASE_BANK_1)
                }
            };
            assert_eq!(recorded, base);
            entry = at.next();
        }
    }
}

/// Each Wi-Fi entry takes the fine pair of the population of its encoded
/// gain's bits 4..=9; a shared entry takes none.
#[test]
fn each_entry_takes_the_fine_pair_of_its_population() {
    use crate::rx::gain_calibration::{FINE_CODES, PhyRxGainTables};
    let mut fine = [[0_u16; 2]; FINE_CODES];
    for (code, pair) in (0_u16..).zip(fine.iter_mut()) {
        *pair = [0x10 + code, 0x20 + code];
    }
    let distinct = PhyRxGainTables {
        wifi_index_dc: [[1, 2]; 8],
        wifi_fine_dc: fine,
        shared_index_dc: [[3, 4]; 11],
    };
    let parameters = PhyRxGainMemoryParameters { wifi_auxiliary: 5 };
    let mut populations = [0_usize; 7];
    for bank in [PhyRxGainBank::Wifi, PhyRxGainBank::Shared] {
        let table = *crate::rx::gain::generated_table(bank);
        let mut entry = super::PhyRxGainEntry::FIRST;
        loop {
            let population = ((entry.read(&table.words) >> 4) & 0x3f).count_ones() as usize;
            let code = population.min(FINE_CODES - 1);
            // A Wi-Fi entry sees its own code's pair in every place; a
            // shared one sees no fine pair at all.
            let expected = PhyRxGainTables {
                wifi_fine_dc: match bank {
                    PhyRxGainBank::Wifi => [fine[code]; FINE_CODES],
                    PhyRxGainBank::Shared => [[0; 2]; FINE_CODES],
                },
                ..distinct
            };
            assert_eq!(
                phy_generated_rx_gain_memory_entry(&distinct, parameters, bank, &table, entry),
                phy_generated_rx_gain_memory_entry(&expected, parameters, bank, &table, entry),
                "{bank:?} entry {}",
                entry.get()
            );
            if bank == PhyRxGainBank::Wifi {
                populations[population] += 1;
            }
            match entry.next() {
                Some(next) if entry.to_u8() != table.last_index => entry = next,
                _ => break,
            }
        }
    }
    // Every fine code is taken by some Wi-Fi entry. No generated entry's
    // population passes the last code: the vendor's saturation is never
    // reached by the tables the generator makes.
    assert!(
        populations[..FINE_CODES]
            .iter()
            .all(|&entries| entries != 0)
    );
    assert!(
        populations[FINE_CODES..]
            .iter()
            .all(|&entries| entries == 0)
    );
}
