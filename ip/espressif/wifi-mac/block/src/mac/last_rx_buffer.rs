//! The six rules of the last receive buffer.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use super::Mac;
use crate::registers::LastRxBuffer;

/// One rule: where to look in a frame, what to find there and which of its bits count. That reading
/// is ours, by the numbers alone; what the MAC does by a rule was not seen.
struct Rule {
    place: u32,
    pattern: u32,
    mask: u32,
}

/// The type behind LLC and SNAP.
const TYPE: u32 = 0x0002_3006;
/// The ports of an IPv4 packet without options.
const PORTS: u32 = 0x0002_301c;
/// The protocol of an IPv4 packet.
const PROTOCOL: u32 = 0x0002_3011;

/// The vendor's six rules.
///
/// SOURCE(esp32s31): BLOB_LIBPP_MAC_LAST_RXBUF_INIT, read by BLOB_LIBPP_LAST_RX_RULES_20261227.
const RULES: [Rule; 6] = {
    const fn rule(place: u32, pattern: u32, mask: u32) -> Rule {
        Rule {
            place,
            pattern,
            mask,
        }
    }
    [
        // ARP.
        rule(TYPE, 0x0608, 0xffff),
        // The type 08 08, which we know no protocol of; IPv4 is 08 00.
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

/// `rule` at its place, in the vendor's store order.
fn store<P: Placement>(table: &mut LastRxBuffer<P>, index: Index<6>, rule: &Rule) {
    table.write_last_rx_rule_place(index, |w| {
        w.set_value(rule.place);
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
        let table = &mut self.last_rx_buffer;
        for (index, rule) in Index::every().zip(&RULES) {
            store(table, index, rule);
        }

        // Preserve the two distinct fresh-read edges from the complete leaf.
        table.modify_last_rx_buffer_control(|w| {
            w.set_bits_8_13_opaque(U32::constant::<0x3f>());
        });
        table.modify_last_rx_buffer_control(|w| {
            w.set_bits_1_6_opaque(U32::constant::<0x3f>());
        });
        self.rx_csi_control.modify_rx_csi_control(|w| {
            w.set_last_rx_buffer_rules();
        });
    }
}

#[cfg(test)]
mod tests;
