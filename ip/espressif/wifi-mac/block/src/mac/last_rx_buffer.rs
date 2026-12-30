//! The rules of the last receive buffer. While one is on, the ring's last buffer is kept for a data frame that meets a rule
//! and for a management frame, which needs none; any other data frame is refused, without an acknowledgement. There is
//! one such buffer, and the first frame that may have it has it, a ping before a beacon too. The vendor has six rules, on
//! for the station's interface and the access point's; a rule that is on and does not name an interface would end the
//! keeping there, for management frames too. Of the MAC's seven places the last stays free.
//!
//! SOURCE(esp32s31): HW_WIFIMAC_LAST_RX_BUFFER_RULES_20261230, HW_WIFIMAC_LAST_RX_BUFFER_KEEPS_FOR_20261230.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use super::Mac;
use crate::registers::{
    MacWords,
    last_rx_rule_place::{COUNT, Origin},
};

/// One rule: the octet of a data frame's body to look from, behind a cipher's header, what to find there and which of its
/// bits count.
struct Rule {
    offset: u8,
    pattern: u32,
    mask: u32,
}

/// The type behind LLC and SNAP.
const TYPE: u8 = 0x06;
/// The ports of an IPv4 packet without options.
const PORTS: u8 = 0x1c;
/// The protocol of an IPv4 packet.
const PROTOCOL: u8 = 0x11;
/// The station's interface and the access point's, a bit each.
const INTERFACES: U32<4> = U32::constant::<0b11>();

/// The vendor's six rules.
///
/// SOURCE(esp32s31): BLOB_LIBPP_MAC_LAST_RXBUF_INIT, read by BLOB_LIBPP_LAST_RX_RULES_20261227.
const RULES: [Rule; 6] = {
    const fn rule(offset: u8, pattern: u32, mask: u32) -> Rule {
        Rule {
            offset,
            pattern,
            mask,
        }
    }
    [
        // ARP.
        rule(TYPE, 0x0608, 0xffff),
        // 08 08, Frame Relay ARP (IANA, IEEE 802 Numbers; IETF RFC 1701).
        rule(TYPE, 0x0808, 0xffff),
        // EAPOL.
        rule(TYPE, 0x8e88, 0xffff),
        // DHCP, a server's answer and a client's request.
        rule(PORTS, 0x4400_4300, 0xffff_ffff),
        rule(PORTS, 0x4300_4400, 0xffff_ffff),
        // ICMP.
        rule(PROTOCOL, 0x01, 0xff),
    ]
};

/// `on`, the rules by a bit each, the first by the highest, with the first six on; the seventh's, the lowest, stays.
const fn with_six(on: U32<7>) -> U32<7> {
    U32::field::<0>(U32::<6>::constant::<0b11_1111>().place::<1>(on.get()))
}

/// `rule` at its place, in the vendor's store order.
fn store<P: Placement>(table: &mut MacWords<P>, index: Index<COUNT>, rule: &Rule) {
    table.write_last_rx_rule_place(index, |w| {
        w.set_offset(rule.offset)
            .set_interfaces(INTERFACES)
            .set_origin(Origin::Body);
    });
    table.write_last_rx_rule_pattern(index, |w| {
        w.set_value(rule.pattern);
    });
    table.write_last_rx_rule_mask(index, |w| {
        w.set_value(rule.mask);
    });
}

impl<P: Placement> Mac<P> {
    /// Publish all six rules, then their three enable edges.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::mac_last_rxbuf_init`, size
    /// `0xd2` (BLOB_LIBPP_MAC_LAST_RXBUF_INIT).
    pub(crate) fn init_last_rx_buffer(&mut self) {
        let words = &mut self.words;
        for (index, rule) in Index::every().zip(&RULES) {
            store(words, index, rule);
        }

        // Rule k is on by the bits 6-k and 13-k. Preserve the two distinct fresh-read edges from the complete leaf.
        words.modify_last_rx_buffer_control(|w| {
            w.set_rules_on_high(with_six(w.rules_on_high()));
        });
        words.modify_last_rx_buffer_control(|w| {
            w.set_rules_on_low(with_six(w.rules_on_low()));
        });
        self.words.modify_rx_csi_control(|w| {
            w.set_last_rx_buffer_rules();
        });
    }
}

#[cfg(test)]
mod tests;
