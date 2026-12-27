//! The receive address of each interface.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use super::{Mac, MacAddress};
use crate::registers::{
    address_high::{self, RxPolicyEnable},
    address_low,
    dictionaries::Interface,
};

/// The interface's element of the four-entry interface register arrays.
pub const fn interface_index(interface: Interface) -> Index<{ address_low::COUNT }> {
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
    ///
    /// SOURCE(esp32s31): `BLOB_LIBPP_RX_POLICY_RUN_20261228`, `ic_set_mac` run against this.
    pub fn publish_address(&mut self, interface: Interface, address: MacAddress) {
        let index = interface_index(interface);
        let (bytes_0_3, bytes_4_5) = address.words();
        let words = &mut self.words;
        words.store_address_low(index, address_low::Whole { bytes_0_3 });
        words.store_address_high(
            index,
            address_high::Whole {
                bytes_4_5,
                rx_policy_enable: RxPolicyEnable::Disabled,
                bits_17_31_opaque: U32::ZERO,
            },
        );
        words.modify_address_high(index, |w| {
            w.set_rx_policy_enable(RxPolicyEnable::Enabled);
        });
    }
}

#[cfg(test)]
mod tests;
