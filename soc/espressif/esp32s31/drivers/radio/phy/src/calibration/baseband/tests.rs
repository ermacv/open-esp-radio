use super::{
    IqCorrection, PhyGainMemoryEntry, PhyRxGainBank, PhyRxGainMemoryParameters, ReceiveDcPair,
    TX_CFR_ENTRIES, phy_generated_rx_gain_memory_entry, tx_cfr_data,
};
use crate::rx::gain_calibration::{FineCode, FineStep};

#[test]
fn rx_gain_generator_reproduces_both_cold_parent_tables() {
    let wifi = *crate::rx::gain::generated_table(PhyRxGainBank::Wifi);
    assert_eq!(wifi.last.get(), 71);
    assert_eq!(wifi.words[0].get(), 0x0004_0003);
    assert_eq!(wifi.words[70].get(), 0x0007_f3c4);
    assert_eq!(wifi.words[71].get(), 0x0007_f3c5);
    assert_ne!(wifi.words[70].get(), 0);
    assert_ne!(wifi.words[71].get(), 0);
    assert_eq!(wifi.words[72].get(), 0);

    let shared = *crate::rx::gain::generated_table(PhyRxGainBank::Shared);
    assert_eq!(shared.last.get(), 75);
    assert_eq!(shared.words[0].get(), 0x0004_0000);
    assert_eq!(shared.words[74].get(), 0x0007_f380);
    assert_eq!(shared.words[75].get(), 0x0007_f381);
    assert_eq!(shared.words[76].get(), 0);
}

#[test]
fn rx_gain_memory_entry_uses_only_copied_owner_state() {
    let mut wifi_index_dc = [ReceiveDcPair::UNMEASURED; 8];
    wifi_index_dc[0] = ReceiveDcPair::of([3, 4]);
    let tables = crate::rx::gain_calibration::PhyRxGainTables {
        wifi_index_dc,
        wifi_fine_dc: [ReceiveDcPair::of([11, 22]); crate::rx::gain_calibration::FINE_CODES],
        shared_index_dc: [ReceiveDcPair::UNMEASURED; 11],
    };
    let parameters = PhyRxGainMemoryParameters {
        wifi_auxiliary: IqCorrection::new(0, 5),
    };
    let table = *crate::rx::gain::generated_table(PhyRxGainBank::Wifi);
    assert_eq!(
        phy_generated_rx_gain_memory_entry(
            &tables,
            parameters,
            PhyRxGainBank::Wifi,
            &table,
            super::PhyRxGainEntry::FIRST
        ),
        PhyGainMemoryEntry::generated_receive(
            oer_ip_espressif_fe_block::pbus_memory::TableMemoryIndex::new(0),
            ReceiveDcPair::of([11, 22]).codes(),
            ReceiveDcPair::of([3, 4]).codes(),
            IqCorrection::new(0, 5),
            table.words[0],
            oer_ip_espressif_fe_block::pbus_memory::MixerDigitalGain::constant::<7>(),
            crate::analog::pbus::RX_PATH,
        )
    );
}

#[test]
fn the_table_is_ten_prefix_words_then_zero() {
    use oer_portable_values_bounded::Index;
    let words = Index::<TX_CFR_ENTRIES>::array().map(tx_cfr_data);
    assert_eq!(words.len(), 32);
    assert!(words[..10].iter().all(|&word| word == 0xe13));
    assert!(words[10..].iter().all(|&word| word == 0));
}

#[test]
fn every_generated_word_records_the_base_gain_it_came_from() {
    for bank in [PhyRxGainBank::Wifi, PhyRxGainBank::Shared] {
        let table = *crate::rx::gain::generated_table(bank);
        let mut entry = Some(super::PhyRxGainEntry::FIRST);
        while let Some(at) = entry
            && at <= table.last
        {
            let word = at.read(&table.words).get() >> 12;
            let recorded = match at.read(&table.sources) {
                super::PhyRxGainSource::Wifi(source) => {
                    source.read(&super::PHY_RX_GAIN_BASE_BANK_0)
                }
                super::PhyRxGainSource::Shared(source) => {
                    source.read(&super::PHY_RX_GAIN_BASE_BANK_1)
                }
            };
            assert_eq!(
                recorded.encoded(FineCode::NONE, FineStep::FIRST).get() >> 12,
                word
            );
            entry = at.next();
        }
    }
}

/// Each Wi-Fi entry takes the fine pair of the population of its encoded
/// gain's bits 4..=9; a shared entry takes none.
#[test]
fn each_entry_takes_the_fine_pair_of_its_population() {
    use crate::rx::gain_calibration::{FINE_CODES, PhyRxGainTables};
    let mut fine = [ReceiveDcPair::UNMEASURED; FINE_CODES];
    for (code, pair) in (0_u16..).zip(fine.iter_mut()) {
        *pair = ReceiveDcPair::of([0x10 + code, 0x20 + code]);
    }
    let distinct = PhyRxGainTables {
        wifi_index_dc: [ReceiveDcPair::of([1, 2]); 8],
        wifi_fine_dc: fine,
        shared_index_dc: [ReceiveDcPair::of([3, 4]); 11],
    };
    let parameters = PhyRxGainMemoryParameters {
        wifi_auxiliary: IqCorrection::new(0, 5),
    };
    let mut populations = [0_usize; 7];
    for bank in [PhyRxGainBank::Wifi, PhyRxGainBank::Shared] {
        let table = *crate::rx::gain::generated_table(bank);
        let mut entry = super::PhyRxGainEntry::FIRST;
        loop {
            let population = ((entry.read(&table.words).get() >> 4) & 0x3f).count_ones() as usize;
            let code = population.min(FINE_CODES - 1);
            // A Wi-Fi entry sees its own code's pair in every place; a
            // shared one sees no fine pair at all.
            let expected = PhyRxGainTables {
                wifi_fine_dc: match bank {
                    PhyRxGainBank::Wifi => [fine[code]; FINE_CODES],
                    PhyRxGainBank::Shared => [ReceiveDcPair::UNMEASURED; FINE_CODES],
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
                Some(next) if entry != table.last => entry = next,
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

/// `phy_rx_table_init` publishes its 79 fixed-form entries each at its own
/// place, 0 to 78, in order.
#[test]
fn the_rx_table_s_entries_lie_at_their_own_places() {
    let mut place = 0_u8;
    for index in super::PhyRxTableEntry::every() {
        assert_eq!(
            super::phy_rx_table_gain_entry(index),
            oer_ip_espressif_fe_block::pbus_memory::PhyGainMemoryEntry::receive_table(
                oer_ip_espressif_fe_block::pbus_memory::TableMemoryIndex::new(place),
                crate::analog::pbus::RX_PATH
            ),
            "{place}"
        );
        place += 1;
    }
    assert_eq!(place, 79);
}
