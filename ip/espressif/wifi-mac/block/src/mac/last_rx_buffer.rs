//! The rules of the last receive buffer: with one of them on the ring's last buffer is kept for a management frame,
//! which needs no rule, and for a data frame that meets a rule; any other data frame is refused, without an
//! acknowledgement. There is one such buffer, and the first frame that may have it has it.
//!
//! Which data frames matter is no fact of the MAC: the table is its caller's ([`Beside::LAST_BUFFER`]).
//!
//! SOURCE(esp32s31): HW_WIFIMAC_LAST_RX_BUFFER_RULES_20261230, HW_WIFIMAC_LAST_RX_BUFFER_KEEPS_FOR_20261230.
//!
//! [`Beside::LAST_BUFFER`]: crate::Beside::LAST_BUFFER

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use super::Mac;
use crate::registers::last_rx_rule_place::{COUNT, Origin};

/// Both interfaces, a bit each. A rule that is on and does not name an interface ends the keeping there, for every rule and
/// for a management frame too, so none is made for one alone.
///
/// SOURCE(esp32s31): HW_WIFIMAC_LAST_RX_BUFFER_KEEPS_FOR_20261230.
const BOTH_INTERFACES: U32<4> = U32::constant::<0b11>();

/// One rule: where to look in a data frame and what to find there.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LastBufferRule {
    offset: u8,
    pattern: u32,
    mask: u32,
}

impl LastBufferRule {
    /// The frame's body has `octets` from its octet `AT` on: the LLC header is at its first octet, and a cipher's header is
    /// no part of it. Of one to four octets:
    ///
    /// ```compile_fail,E0080
    /// use oer_ip_espressif_wifi_mac_block::LastBufferRule;
    /// const NOTHING: LastBufferRule = LastBufferRule::in_body::<6, 0>([]);
    /// ```
    pub const fn in_body<const AT: u8, const N: usize>(octets: [u8; N]) -> Self {
        const {
            if N == 0 || N > 4 {
                panic!("a rule compares one octet to four");
            }
        }
        let (pattern, mask) = match octets.as_slice() {
            [a] => ([*a, 0, 0, 0], 0xff),
            [a, b] => ([*a, *b, 0, 0], 0xffff),
            [a, b, c] => ([*a, *b, *c, 0], 0x00ff_ffff),
            [a, b, c, d] => ([*a, *b, *c, *d], u32::MAX),
            // No such count builds.
            _ => ([0; 4], 0),
        };
        Self {
            offset: AT,
            pattern: u32::from_le_bytes(pattern),
            mask,
        }
    }
}

/// The rules of a MAC, at its places from the first on. Without one no buffer is kept, for a beacon neither, and the MAC
/// has seven places:
///
/// ```compile_fail,E0080
/// use oer_ip_espressif_wifi_mac_block::LastBufferRules;
/// const NONE: LastBufferRules = LastBufferRules::new(&[]);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LastBufferRules {
    rules: &'static [LastBufferRule],
    /// The rules that are on: rule k by bit 6 - k.
    on: U32<7>,
}

impl LastBufferRules {
    pub const fn new<const N: usize>(rules: &'static [LastBufferRule; N]) -> Self {
        let on = const {
            match N {
                1 => U32::constant::<0b100_0000>(),
                2 => U32::constant::<0b110_0000>(),
                3 => U32::constant::<0b111_0000>(),
                4 => U32::constant::<0b111_1000>(),
                5 => U32::constant::<0b111_1100>(),
                6 => U32::constant::<0b111_1110>(),
                7 => U32::constant::<0b111_1111>(),
                _ => panic!("a table has one rule to seven"),
            }
        };
        Self { rules, on }
    }
}

impl<P: Placement> Mac<P> {
    /// Publish `table`, then its rules' two enables and the whole's, each an edge of its own.
    ///
    /// The order is that of the complete pinned `libpp.a[hal_mac.o]::mac_last_rxbuf_init`, size `0xd2`
    /// (SOURCE(esp32s31): BLOB_LIBPP_MAC_LAST_RXBUF_INIT); its six rules are read by BLOB_LIBPP_LAST_RX_RULES_20261227.
    pub(crate) fn init_last_rx_buffer(&mut self, table: LastBufferRules) {
        let words = &mut self.words;
        for (index, rule) in Index::<COUNT>::every().zip(table.rules) {
            words.write_last_rx_rule_place(index, |w| {
                w.set_offset(rule.offset)
                    .set_interfaces(BOTH_INTERFACES)
                    .set_origin(Origin::Body);
            });
            words.write_last_rx_rule_pattern(index, |w| {
                w.set_value(rule.pattern);
            });
            words.write_last_rx_rule_mask(index, |w| {
                w.set_value(rule.mask);
            });
        }

        words.modify_last_rx_buffer_control(|w| {
            w.set_rules_on_high(table.on);
        });
        words.modify_last_rx_buffer_control(|w| {
            w.set_rules_on_low(table.on);
        });
        words.modify_rx_csi_control(|w| {
            w.set_last_rx_buffer_rules();
        });
    }
}

#[cfg(test)]
mod tests;
