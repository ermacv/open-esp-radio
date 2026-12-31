//! The powers the MAC sends its own frames at: the answers to a Trigger, the
//! immediate responses, and the table a queue's powers come from.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::Index;

use super::Mac;
use crate::registers::immediate_response::{RateIndex, SigMode};

/// The entries of the power table: the sixteen non-HT rate codes and the ten
/// MCSs ([`TxPowerEntry`]).
pub const TX_POWER_ENTRY_COUNT: usize = 26;

/// An index of the PHY's transmit gain table, as the vendor's power table holds it: a signed byte.
/// It is not a power in dBm. A queue's `POWER%s` fields hold its two's complement bits, the words of
/// the MAC's own answers the low six of them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxPowerIndex(i8);

impl TxPowerIndex {
    /// The index `index`.
    pub const fn new(index: i8) -> Self {
        Self(index)
    }

    /// The index of a queue's power `code`.
    pub const fn of_code(code: u8) -> Self {
        Self(code.cast_signed())
    }

    /// The index.
    pub const fn get(self) -> i8 {
        self.0
    }

    /// Its code in a queue's power fields.
    pub const fn code(self) -> u8 {
        self.0.cast_unsigned()
    }
}

/// A resource unit of a 20 MHz PPDU that the MAC answers a Trigger on, by the
/// RU Allocation subfield of the Trigger frame's User Info (IEEE Std
/// 802.11-2024, 9.3.1.22.1). Each has its own power.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PartialRu {
    /// A 26-tone RU, encodings 0 to 8.
    Tones26(Index<9>),
    /// A 52-tone RU, encodings 37 to 40.
    Tones52(Index<4>),
    /// A 106-tone RU, encodings 53 and 54.
    Tones106(Index<2>),
    /// The 242-tone RU, encoding 61.
    Tones242,
}

impl PartialRu {
    /// The RU of an encoding; one the vendor's HAL refuses has none.
    ///
    /// SOURCE(esp32s31): complete
    /// `libnet80211.a[ieee80211_api.o]::esp_wifi_internal_get_partial_ru_max_tx_pwr`
    /// and `libnet80211.a[ieee80211_api.o]::esp_wifi_internal_set_partial_ru_max_tx_pwr`
    /// pass this byte unchanged, by the `ieee80211_ioctl.o` process leaves, to
    /// complete `libpp.a[hal_mac_ctl.o]::hal_mac_get_tb_max_pwr` and
    /// `libpp.a[hal_mac_ctl.o]::hal_mac_set_tb_max_pwr`. Both jump tables
    /// accept 0..=8, 37..=40, 53, 54 and 61 and reject every other value.
    pub const fn from_trigger_encoding(encoding: u8) -> Option<Self> {
        Some(match encoding {
            0 => Self::Tones26(Index::constant::<0>()),
            1 => Self::Tones26(Index::constant::<1>()),
            2 => Self::Tones26(Index::constant::<2>()),
            3 => Self::Tones26(Index::constant::<3>()),
            4 => Self::Tones26(Index::constant::<4>()),
            5 => Self::Tones26(Index::constant::<5>()),
            6 => Self::Tones26(Index::constant::<6>()),
            7 => Self::Tones26(Index::constant::<7>()),
            8 => Self::Tones26(Index::constant::<8>()),
            37 => Self::Tones52(Index::constant::<0>()),
            38 => Self::Tones52(Index::constant::<1>()),
            39 => Self::Tones52(Index::constant::<2>()),
            40 => Self::Tones52(Index::constant::<3>()),
            53 => Self::Tones106(Index::constant::<0>()),
            54 => Self::Tones106(Index::constant::<1>()),
            61 => Self::Tones242,
            _ => return None,
        })
    }
}

/// The PHY's gain-table indices of one rate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxPowerPair {
    pub primary: TxPowerIndex,
    pub alternate: TxPowerIndex,
}

/// A rate's entry in the power table: a non-HT rate's at its rate code, an
/// HT and an HE rate's at 16 and its MCS. The rate's `PLCP1%s.RATE` code does
/// not name it: the field keeps five bits of the vendor's code, so HT MCS 6
/// and 7 with the short guard interval and HE MCS 6 to 9 have the codes of
/// DSSS and CCK rates there.
///
/// There are 26 and not the vendor's 43. The vendor fills 43, one for each
/// value of a rate byte its PHY takes, but reads a byte above 25 ten lower,
/// and nothing of ours reads past 25: every rate has its entry here, and the
/// cold start's words take 0 to 25. So a table by this type holds no entry
/// without a target.
///
/// SOURCE(esp32s31): complete `libpp[hal_mac_tx.o]::hal_mac_tx_set_ppdu`, which indexes
/// `s_phy_get_max_pwr` by the whole rate byte of the frame's flags, a byte
/// above 25 ten lower; `hal_get_tx_pwr` does the same, and complete
/// `hal_init_tx_pwr` fills the 43.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxPowerEntry(Index<TX_POWER_ENTRY_COUNT>);

impl TxPowerEntry {
    /// Every entry, in the table's order.
    pub fn every() -> [Self; TX_POWER_ENTRY_COUNT] {
        Index::array().map(Self)
    }

    /// The entry's place in a table of them.
    pub const fn index(self) -> Index<TX_POWER_ENTRY_COUNT> {
        self.0
    }

    /// The entry of the non-HT rate of `code`.
    pub const fn of_legacy(code: Index<16>) -> Self {
        Self(code.widen())
    }

    /// The entry of the HT or the HE rate of MCS `mcs`.
    pub fn of_mcs(mcs: Index<10>) -> Self {
        Self(mcs.widen().advance(16))
    }
}

/// The entries of the vendor's `s_phy_get_max_pwr` that are read
/// ([`TxPowerEntry`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxPowerTable {
    entries: [TxPowerPair; TX_POWER_ENTRY_COUNT],
}

oer_soc_espressif_family_contracts_layout::zeroed_static! {
    /// MEASURE: the most steps that a frame of any rate may go weaker by: the gain table begins there.
    pub static LEAST: core::sync::atomic::AtomicU32 = zeroed in critical_bss "least";
}

impl TxPowerTable {
    /// The table of `entries`, in the order of [`TxPowerEntry::every`].
    pub const fn new(entries: [TxPowerPair; TX_POWER_ENTRY_COUNT]) -> Self {
        Self { entries }
    }

    /// MEASURE: the least index of the table, none below zero.
    fn least(&self) -> u32 {
        let each = self
            .entries
            .iter()
            .flat_map(|pair| [pair.primary, pair.alternate]);
        each.map(|index| u32::try_from(index.get()).unwrap_or(0))
            .min()
            .unwrap_or(0)
    }

    /// The pair at `entry`.
    pub fn at(&self, entry: TxPowerEntry) -> TxPowerPair {
        entry.0.read(&self.entries)
    }

    /// The primary index of entry `ENTRY`, which a word of the cold start
    /// takes. An entry the table does not hold does not build.
    fn primary<const ENTRY: usize>(&self) -> TxPowerIndex {
        Index::<TX_POWER_ENTRY_COUNT>::constant::<ENTRY>()
            .read(&self.entries)
            .primary
    }
}

/// `base` less `steps` as the vendor takes it: from the byte's unsigned value, nothing below
/// zero; the field's vendor cut keeps its low six bits.
const fn below(base: TxPowerIndex, steps: u8) -> TxPowerIndex {
    TxPowerIndex::of_code(base.code().saturating_sub(steps))
}

impl<P: Placement> Mac<P> {
    /// Replace the power of one RU, the others' kept.
    ///
    /// SOURCE(esp32s31): complete `hal_mac_set_tb_max_pwr` with both its jump tables: one
    /// fresh-read edge of the six-bit field. It runs against this:
    /// `BLOB_LIBPP_TRIGGER_ANSWERS_RUN_20261230`.
    pub fn set_partial_ru_power(&mut self, ru: PartialRu, power: TxPowerIndex) {
        let words = &mut self.words;
        // The packed words hold the 26-, the 52- and the 106-tone RUs in the
        // order of their encodings, five to a word.
        let place: Index<15> = match ru {
            PartialRu::Tones26(at) => at.widen(),
            PartialRu::Tones52(at) => at.widen().advance(9),
            PartialRu::Tones106(at) => at.widen().advance(13),
            PartialRu::Tones242 => {
                words.modify_tb_ru_power_tail(|w| {
                    w.set_tail_power_index_low_bits(power.code());
                });
                return;
            }
        };
        words.modify_tb_ru_power(place.coarse(), |w| {
            match Index::<5>::residue(place.get()).get() {
                0 => w.set_tb_ru_power_0_low_bits(power.code()),
                1 => w.set_tb_ru_power_1_low_bits(power.code()),
                2 => w.set_tb_ru_power_2_low_bits(power.code()),
                3 => w.set_tb_ru_power_3_low_bits(power.code()),
                _ => w.set_tb_ru_power_4_low_bits(power.code()),
            };
        });
    }

    /// Publish the powers of the answers to a Trigger by rate, of the
    /// immediate responses, and of the answers by RU, in this order.
    ///
    /// SOURCE(esp32s31): the complete functions of the pinned `libpp.a` that
    /// `BLOB_LIBPP_HAL_TX_POWER_INIT` records: 56 fresh-read edges, one a field.
    pub fn init_transmit_power(&mut self, table: &TxPowerTable) {
        LEAST.store(table.least(), core::sync::atomic::Ordering::SeqCst);
        self.init_trigger_based_power(table);
        self.init_response_power(table);
        self.init_partial_ru_power(table);
    }

    /// Complete `hal_init_tb_power`: the MCSs 0 to 9.
    fn init_trigger_based_power(&mut self, table: &TxPowerTable) {
        let words = &mut self.words;
        let first = Index::constant::<0>();
        words.modify_tb_power(first, |w| {
            w.set_tb_power_0_low_bits(table.primary::<16>().code());
        });
        words.modify_tb_power(first, |w| {
            w.set_tb_power_1_low_bits(table.primary::<17>().code());
        });
        words.modify_tb_power(first, |w| {
            w.set_tb_power_2_low_bits(table.primary::<18>().code());
        });
        words.modify_tb_power(first, |w| {
            w.set_tb_power_3_low_bits(table.primary::<19>().code());
        });
        let second = Index::constant::<1>();
        words.modify_tb_power(second, |w| {
            w.set_tb_power_0_low_bits(table.primary::<20>().code());
        });
        words.modify_tb_power(second, |w| {
            w.set_tb_power_1_low_bits(table.primary::<21>().code());
        });
        words.modify_tb_power(second, |w| {
            w.set_tb_power_2_low_bits(table.primary::<22>().code());
        });
        words.modify_tb_power(second, |w| {
            w.set_tb_power_3_low_bits(table.primary::<23>().code());
        });
        let third = Index::constant::<2>();
        words.modify_tb_power(third, |w| {
            w.set_tb_power_0_low_bits(table.primary::<24>().code());
        });
        words.modify_tb_power(third, |w| {
            w.set_tb_power_1_low_bits(table.primary::<25>().code());
        });
    }

    /// Complete `hal_init_imrsp_power`: ten words, each a format, a rate and
    /// the power of the rate it looks up.
    fn init_response_power(&mut self, table: &TxPowerTable) {
        let responses = [
            (SigMode::Format0, RateIndex::Rate00, table.primary::<0>()),
            (SigMode::Format0, RateIndex::Rate01, table.primary::<0>()),
            (SigMode::Format0, RateIndex::Rate05, table.primary::<5>()),
            (SigMode::Format0, RateIndex::Rate0b, table.primary::<11>()),
            (SigMode::Format0, RateIndex::Rate0a, table.primary::<10>()),
            (SigMode::Format0, RateIndex::Rate09, table.primary::<9>()),
            (SigMode::Format2, RateIndex::Rate10, table.primary::<16>()),
            (SigMode::Format2, RateIndex::Rate11, table.primary::<17>()),
            (SigMode::Format2, RateIndex::Rate12, table.primary::<18>()),
            (SigMode::Format2, RateIndex::Rate12, table.primary::<18>()),
        ];
        for (word, (format, rate, power)) in Index::every().zip(responses) {
            let words = &mut self.words;
            words.modify_immediate_response(word, |w| {
                w.set_sig_mode(format.into());
            });
            words.modify_immediate_response(word, |w| {
                w.set_rate_index(rate.into());
            });
            words.modify_immediate_response(word, |w| {
                w.set_response_power_index_low_bits(power.code());
            });
        }
    }

    /// Complete `hal_init_tb_ru_power`: the RUs in the order of their
    /// encodings, each at MCS 0's power less its own step.
    ///
    /// The vendor widens the table's signed byte as an unsigned one before it
    /// clamps, and the field keeps six bits after the subtraction: a negative
    /// index comes out as the vendor's does.
    fn init_partial_ru_power(&mut self, table: &TxPowerTable) {
        let words = &mut self.words;
        let base = table.primary::<16>();
        let tones_26 = below(base, 10);
        let tones_52 = below(base, 7);
        let tones_106 = below(base, 4);

        let first = Index::constant::<0>();
        words.modify_tb_ru_power(first, |w| {
            w.set_tb_ru_power_0_low_bits(tones_26.code());
        });
        words.modify_tb_ru_power(first, |w| {
            w.set_tb_ru_power_1_low_bits(tones_26.code());
        });
        words.modify_tb_ru_power(first, |w| {
            w.set_tb_ru_power_2_low_bits(tones_26.code());
        });
        words.modify_tb_ru_power(first, |w| {
            w.set_tb_ru_power_3_low_bits(tones_26.code());
        });
        words.modify_tb_ru_power(first, |w| {
            w.set_tb_ru_power_4_low_bits(tones_26.code());
        });
        let second = Index::constant::<1>();
        words.modify_tb_ru_power(second, |w| {
            w.set_tb_ru_power_0_low_bits(tones_26.code());
        });
        words.modify_tb_ru_power(second, |w| {
            w.set_tb_ru_power_1_low_bits(tones_26.code());
        });
        words.modify_tb_ru_power(second, |w| {
            w.set_tb_ru_power_2_low_bits(tones_26.code());
        });
        words.modify_tb_ru_power(second, |w| {
            w.set_tb_ru_power_3_low_bits(tones_26.code());
        });

        words.modify_tb_ru_power(second, |w| {
            w.set_tb_ru_power_4_low_bits(tones_52.code());
        });
        let third = Index::constant::<2>();
        words.modify_tb_ru_power(third, |w| {
            w.set_tb_ru_power_0_low_bits(tones_52.code());
        });
        words.modify_tb_ru_power(third, |w| {
            w.set_tb_ru_power_1_low_bits(tones_52.code());
        });
        words.modify_tb_ru_power(third, |w| {
            w.set_tb_ru_power_2_low_bits(tones_52.code());
        });

        words.modify_tb_ru_power(third, |w| {
            w.set_tb_ru_power_3_low_bits(tones_106.code());
        });
        words.modify_tb_ru_power(third, |w| {
            w.set_tb_ru_power_4_low_bits(tones_106.code());
        });
        words.modify_tb_ru_power_tail(|w| {
            w.set_tail_power_index_low_bits(base.code());
        });
    }
}

#[cfg(test)]
mod tests;
