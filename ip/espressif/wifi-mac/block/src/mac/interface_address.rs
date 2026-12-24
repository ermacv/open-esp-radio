//! The receive address of each interface.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use super::Mac;
use crate::registers::{
    address_high::{self, RxPolicyEnable},
    address_low, config,
    dictionaries::Interface,
};

/// The interface's element of the four-entry interface register arrays.
pub const fn interface_index(interface: Interface) -> Index<{ config::COUNT }> {
    match interface {
        Interface::Station => Index::constant::<0>(),
        Interface::AccessPoint => Index::constant::<1>(),
        Interface::Context2 => Index::constant::<2>(),
        Interface::Context3 => Index::constant::<3>(),
    }
}

impl<P: Placement> Mac<P> {
    /// Publish the interface's address and let the receive policy match it.
    ///
    /// SOURCE(esp32s31,esp32c5): complete pinned
    /// `libpp.a[hal_mac.o]::hal_mac_set_addr`: the full-word store of the
    /// address's low four octets, the store from zero of its high two, neither
    /// read before, and the fresh-read RMW that sets the receive-policy enable.
    /// That last edge must not be folded into the store before it.
    pub fn publish_address(&mut self, interface: Interface, address: [u8; 6]) {
        let index = interface_index(interface);
        let [a0, a1, a2, a3, a4, a5] = address;
        let block = &mut self.interface_address;
        block.store_address_low(
            index,
            address_low::Whole {
                bytes_0_3: u32::from_le_bytes([a0, a1, a2, a3]),
            },
        );
        block.store_address_high(
            index,
            address_high::Whole {
                bytes_4_5: u16::from_le_bytes([a4, a5]),
                rx_policy_enable: RxPolicyEnable::Disabled,
                bits_17_31_opaque: U32::ZERO,
            },
        );
        block.modify_address_high(index, |w| {
            w.set_rx_policy_enable(RxPolicyEnable::Enabled);
        });
    }
}

#[cfg(test)]
mod tests;
