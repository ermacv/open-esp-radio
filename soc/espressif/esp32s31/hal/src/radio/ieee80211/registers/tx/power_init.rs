//! Generated-PAC ownership for the complete cold MAC TX-power publication.

use oer_portable_values_bounded::Index;

use crate::radio::ieee80211::registers::{MacPlacement, WifiRadioRegisters, element};

/// The entries of the power table: the sixteen non-HT rate codes and the ten
/// MCSs ([`MacTxPowerEntry`]).
pub const MAC_TX_POWER_ENTRY_COUNT: usize = 26;

/// One six-bit PHY gain-table index stored by the MAC.
///
/// This is not dBm. The private field prevents safe upper layers from
/// truncating an arbitrary byte into a six-bit MMIO field.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacTxPowerIndex(
    oer_portable_values_bounded::bits::U32<
        { oer_ip_espressif_wifi_mac_block::registers::tb_ru_power_tail::POWER_INDEX_WIDTH },
    >,
);

impl MacTxPowerIndex {
    pub const fn new(value: u8) -> Option<Self> {
        match oer_portable_values_bounded::bits::U32::new(value as u32) {
            Ok(bits) => Some(Self(bits)),
            Err(_) => None,
        }
    }

    pub const fn value(self) -> u8 {
        self.0.get() as u8
    }

    /// The index as the six-bit RU power fields hold it.
    const fn field(
        self,
    ) -> oer_portable_values_bounded::bits::U32<
        { oer_ip_espressif_wifi_mac_block::registers::tb_ru_power_tail::POWER_INDEX_WIDTH },
    > {
        self.0
    }
}

/// A Trigger RU allocation for which the S31 exposes runtime TX-power state:
/// the RUs of a 20 MHz PPDU, by the RU Allocation subfield of the Trigger
/// frame's User Info (IEEE Std 802.11ax-2021, 9.3.1.22.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacPartialRuPowerSelector {
    /// A 26-tone RU, encodings 0 to 8.
    Tones26(oer_portable_values_bounded::Index<9>),
    /// A 52-tone RU, encodings 37 to 40.
    Tones52(oer_portable_values_bounded::Index<4>),
    /// A 106-tone RU, encodings 53 and 54.
    Tones106(oer_portable_values_bounded::Index<2>),
    /// The 242-tone RU, encoding 61.
    Tones242,
}

impl MacPartialRuPowerSelector {
    /// Admit exactly the selector set accepted by the complete vendor HAL.
    ///
    /// SOURCE: `libnet80211.a[ieee80211_api.o]` complete
    /// `esp_wifi_internal_{get,set}_partial_ru_max_tx_pwr` and
    /// `[ieee80211_ioctl.o]` process leaves pass this byte unchanged to
    /// complete `libpp.a[hal_mac_ctl.o]::
    /// hal_mac_{get,set}_tb_max_pwr`. Both relocation-complete jump tables
    /// accept 0..=8, 37..=40, 53, 54 and 61 and reject every other value.
    pub const fn from_trigger_encoding(value: u8) -> Option<Self> {
        use oer_portable_values_bounded::Index;
        match value {
            0..=8 => Some(Self::Tones26(Index::clamped(value as usize))),
            37..=40 => Some(Self::Tones52(Index::clamped(value as usize - 37))),
            53 | 54 => Some(Self::Tones106(Index::clamped(value as usize - 53))),
            61 => Some(Self::Tones242),
            _ => None,
        }
    }

    pub const fn trigger_encoding(self) -> u8 {
        match self {
            Self::Tones26(at) => at.to_u8(),
            Self::Tones52(at) => 37 + at.to_u8(),
            Self::Tones106(at) => 53 + at.to_u8(),
            Self::Tones242 => 61,
        }
    }
}

/// Calibrated PHY gain-table indices for one MAC rate.
///
/// These values are signed indices after the ROM divides its quarter-unit
/// target-power values by four. They are not dBm.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacTxPowerPair {
    pub primary: i8,
    pub alternate: i8,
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
/// SOURCE: complete `libpp[hal_mac_tx.o]::hal_mac_tx_set_ppdu`, which indexes
/// `s_phy_get_max_pwr` by the whole rate byte of the frame's flags, a byte
/// above 25 ten lower; `hal_get_tx_pwr` does the same, and complete
/// `hal_init_tx_pwr` fills the 43.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacTxPowerEntry(Index<MAC_TX_POWER_ENTRY_COUNT>);

impl MacTxPowerEntry {
    /// Every entry, in the table's order.
    pub fn every() -> [Self; MAC_TX_POWER_ENTRY_COUNT] {
        Index::every().map(Self)
    }

    /// The entry's place in a table of them.
    pub const fn index(self) -> Index<MAC_TX_POWER_ENTRY_COUNT> {
        self.0
    }

    /// The entry of the non-HT rate of `code`.
    pub(super) const fn of_legacy(code: Index<16>) -> Self {
        Self(code.widen())
    }

    /// The entry of the HT or the HE rate of MCS `mcs`.
    pub(super) fn of_mcs(mcs: Index<10>) -> Self {
        Self(mcs.widen().advance(16))
    }
}

/// Rust-owned replacement for the entries of vendor `s_phy_get_max_pwr` that
/// are read ([`MacTxPowerEntry`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacTxPowerTable {
    entries: [MacTxPowerPair; MAC_TX_POWER_ENTRY_COUNT],
}

impl MacTxPowerTable {
    /// The table of `entries`, in the order of [`MacTxPowerEntry::every`].
    pub const fn new(entries: [MacTxPowerPair; MAC_TX_POWER_ENTRY_COUNT]) -> Self {
        Self { entries }
    }

    /// The pair at `entry`.
    pub fn at(&self, entry: MacTxPowerEntry) -> MacTxPowerPair {
        entry.0.read(&self.entries)
    }

    /// The primary byte of entry `ENTRY`, which a word of the cold start
    /// takes. An entry the table does not hold does not build.
    fn primary<const ENTRY: usize>(&self) -> u8 {
        Index::<MAC_TX_POWER_ENTRY_COUNT>::constant::<ENTRY>()
            .read(&self.entries)
            .primary as u8
    }
}

/// The RU delta of `base` above `floor`, clamped at zero, as the vendor's
/// byte; the field's vendor cut keeps its low six bits.
fn relative_index(base: u8, floor: u8) -> u8 {
    base.max(floor).wrapping_sub(floor)
}

/// The field that holds an RU's power: a lane of one of the three packed
/// words, or the word after them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PartialRuPowerSlot {
    Packed {
        word: oer_portable_values_bounded::Index<3>,
        lane: oer_portable_values_bounded::Index<5>,
    },
    Tail,
}

/// The packed words hold the 26-, the 52- and the 106-tone RUs in the order
/// of their encodings, five to a word.
fn partial_ru_power_slot(selector: MacPartialRuPowerSelector) -> PartialRuPowerSlot {
    let place = match selector {
        MacPartialRuPowerSelector::Tones26(at) => at.widen::<15>(),
        MacPartialRuPowerSelector::Tones52(at) => at.widen().advance(9),
        MacPartialRuPowerSelector::Tones106(at) => at.widen().advance(13),
        MacPartialRuPowerSelector::Tones242 => return PartialRuPowerSlot::Tail,
    };
    PartialRuPowerSlot::Packed {
        word: place.coarse(),
        lane: oer_portable_values_bounded::Index::residue(place.get()),
    }
}

impl<M: MacPlacement> WifiRadioRegisters<M> {
    /// Replace the runtime maximum TX-power index for one partial RU.
    ///
    /// SOURCE: complete `hal_mac_set_tb_max_pwr` including both relocation
    /// jump tables. It performs one fresh-read RMW of the selected six-bit
    /// field and preserves all adjacent RU values.
    pub fn set_partial_ru_max_tx_power(
        &mut self,
        selector: MacPartialRuPowerSelector,
        power: MacTxPowerIndex,
    ) {
        let init = &mut self.mac.wifi_mac_tx_power_init;
        let value = power.field();
        match partial_ru_power_slot(selector) {
            PartialRuPowerSlot::Packed { word, lane } => {
                init.modify_tb_ru_power(word, |w| {
                    match lane.get() {
                        0 => w.set_power_0(value),
                        1 => w.set_power_1(value),
                        2 => w.set_power_2(value),
                        3 => w.set_power_3(value),
                        _ => w.set_power_4(value),
                    };
                });
            }
            PartialRuPowerSlot::Tail => {
                init.modify_tb_ru_power_tail(|w| {
                    w.set_power_index(value);
                });
            }
        }
    }

    /// Publish the complete TB, immediate-response and TB-RU power tables.
    ///
    /// SOURCE: complete pinned `libpp.a` functions recorded as
    /// `BLOB_LIBPP_HAL_TX_POWER_INIT`. This method preserves all 56
    /// fresh-read RMW edges and their original child-call order.
    pub fn initialize_mac_tx_power(&mut self, table: &MacTxPowerTable) {
        let init = &mut self.mac.wifi_mac_tx_power_init;

        // Complete hal_init_tb_power: rates 16..=25, one six-bit field per RMW.
        let tb0 = element::<3>(0);
        init.modify_tb_power(tb0, |w| {
            w.set_tb_power_0_low_bits(table.primary::<16>());
        });
        init.modify_tb_power(tb0, |w| {
            w.set_tb_power_1_low_bits(table.primary::<17>());
        });
        init.modify_tb_power(tb0, |w| {
            w.set_tb_power_2_low_bits(table.primary::<18>());
        });
        init.modify_tb_power(tb0, |w| {
            w.set_tb_power_3_low_bits(table.primary::<19>());
        });
        let tb1 = element::<3>(1);
        init.modify_tb_power(tb1, |w| {
            w.set_tb_power_0_low_bits(table.primary::<20>());
        });
        init.modify_tb_power(tb1, |w| {
            w.set_tb_power_1_low_bits(table.primary::<21>());
        });
        init.modify_tb_power(tb1, |w| {
            w.set_tb_power_2_low_bits(table.primary::<22>());
        });
        init.modify_tb_power(tb1, |w| {
            w.set_tb_power_3_low_bits(table.primary::<23>());
        });
        let tb2 = element::<3>(2);
        init.modify_tb_power(tb2, |w| {
            w.set_tb_power_0_low_bits(table.primary::<24>());
        });
        init.modify_tb_power(tb2, |w| {
            w.set_tb_power_1_low_bits(table.primary::<25>());
        });

        // Complete hal_init_imrsp_power. Each tuple is
        // (format, encoded rate, the power at the table lookup rate). The
        // blob replaces these three fields through three separate RMWs for
        // every command word.
        let response: [(
            oer_ip_espressif_wifi_mac_block::registers::immediate_response::SigMode,
            oer_ip_espressif_wifi_mac_block::registers::immediate_response::RateIndex,
            u8,
        ); 10] = [
            (
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::SigMode::Format0,
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::RateIndex::Rate00,
                table.primary::<0>(),
            ),
            (
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::SigMode::Format0,
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::RateIndex::Rate01,
                table.primary::<0>(),
            ),
            (
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::SigMode::Format0,
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::RateIndex::Rate05,
                table.primary::<5>(),
            ),
            (
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::SigMode::Format0,
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::RateIndex::Rate0b,
                table.primary::<11>(),
            ),
            (
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::SigMode::Format0,
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::RateIndex::Rate0a,
                table.primary::<10>(),
            ),
            (
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::SigMode::Format0,
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::RateIndex::Rate09,
                table.primary::<9>(),
            ),
            (
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::SigMode::Format2,
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::RateIndex::Rate10,
                table.primary::<16>(),
            ),
            (
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::SigMode::Format2,
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::RateIndex::Rate11,
                table.primary::<17>(),
            ),
            (
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::SigMode::Format2,
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::RateIndex::Rate12,
                table.primary::<18>(),
            ),
            (
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::SigMode::Format2,
                oer_ip_espressif_wifi_mac_block::registers::immediate_response::RateIndex::Rate12,
                table.primary::<18>(),
            ),
        ];
        for (word, (format, encoded_rate, power)) in response.into_iter().enumerate() {
            let response = element::<10>(word);
            init.modify_immediate_response(response, |w| {
                w.set_sig_mode(format.into());
            });
            init.modify_immediate_response(response, |w| {
                w.set_rate_index(encoded_rate.into());
            });
            init.modify_immediate_response(response, |w| {
                w.set_response_power_index_low_bits(power);
            });
        }

        // Complete hal_init_tb_ru_power and the complete setter jump tables.
        // The complete leaf zero-extends the signed table byte before each
        // unsigned clamp. The six-bit cut is the fields' vendor cut, after
        // the subtraction: negative i8 values therefore retain the blob's
        // modulo-256 then modulo-64 behavior.
        let base = table.primary::<16>();
        let delta_10 = relative_index(base, 10);
        let delta_7 = relative_index(base, 7);
        let delta_4 = relative_index(base, 4);

        // Selectors 0..=8.
        let ru0 = element::<3>(0);
        init.modify_tb_ru_power(ru0, |w| {
            w.set_tb_ru_power_0_low_bits(delta_10);
        });
        init.modify_tb_ru_power(ru0, |w| {
            w.set_tb_ru_power_1_low_bits(delta_10);
        });
        init.modify_tb_ru_power(ru0, |w| {
            w.set_tb_ru_power_2_low_bits(delta_10);
        });
        init.modify_tb_ru_power(ru0, |w| {
            w.set_tb_ru_power_3_low_bits(delta_10);
        });
        init.modify_tb_ru_power(ru0, |w| {
            w.set_tb_ru_power_4_low_bits(delta_10);
        });
        let ru1 = element::<3>(1);
        init.modify_tb_ru_power(ru1, |w| {
            w.set_tb_ru_power_0_low_bits(delta_10);
        });
        init.modify_tb_ru_power(ru1, |w| {
            w.set_tb_ru_power_1_low_bits(delta_10);
        });
        init.modify_tb_ru_power(ru1, |w| {
            w.set_tb_ru_power_2_low_bits(delta_10);
        });
        init.modify_tb_ru_power(ru1, |w| {
            w.set_tb_ru_power_3_low_bits(delta_10);
        });

        // Selectors 37..=40.
        init.modify_tb_ru_power(ru1, |w| {
            w.set_tb_ru_power_4_low_bits(delta_7);
        });
        let ru2 = element::<3>(2);
        init.modify_tb_ru_power(ru2, |w| {
            w.set_tb_ru_power_0_low_bits(delta_7);
        });
        init.modify_tb_ru_power(ru2, |w| {
            w.set_tb_ru_power_1_low_bits(delta_7);
        });
        init.modify_tb_ru_power(ru2, |w| {
            w.set_tb_ru_power_2_low_bits(delta_7);
        });

        // Selectors 53, 54 and 61.
        init.modify_tb_ru_power(ru2, |w| {
            w.set_tb_ru_power_3_low_bits(delta_4);
        });
        init.modify_tb_ru_power(ru2, |w| {
            w.set_tb_ru_power_4_low_bits(delta_4);
        });
        init.modify_tb_ru_power_tail(|w| {
            w.set_tail_power_index_low_bits(base);
        });
    }
}

#[cfg(test)]
mod tests;
