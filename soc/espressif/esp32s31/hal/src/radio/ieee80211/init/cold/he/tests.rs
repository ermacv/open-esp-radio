//! The power table the cold start asks for.

use oer_ip_espressif_wifi_mac_block::{TX_POWER_ENTRY_COUNT, TxPowerEntry, TxPowerPair};

use super::{MacTxPowerSource, query_tx_power_table};

/// The table is asked once for each entry, in their order, and holds both
/// bytes of each answer at it.
#[test]
fn a_queried_table_holds_each_entrys_answer() {
    struct Numbered(i8);
    impl MacTxPowerSource for Numbered {
        fn mac_tx_power_pair(&mut self, entry: TxPowerEntry) -> TxPowerPair {
            assert_eq!(entry.index().get(), usize::from(self.0.unsigned_abs()));
            self.0 += 1;
            TxPowerPair {
                primary: self.0,
                alternate: -self.0,
            }
        }
    }
    let mut source = Numbered(0);
    let table = query_tx_power_table(&mut source);
    assert_eq!(usize::from(source.0.unsigned_abs()), TX_POWER_ENTRY_COUNT);
    for (entry, number) in TxPowerEntry::every().into_iter().zip(1_i8..) {
        assert_eq!(
            table.at(entry),
            TxPowerPair {
                primary: number,
                alternate: -number,
            }
        );
    }
}
