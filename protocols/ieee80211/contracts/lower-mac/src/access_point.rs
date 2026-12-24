//! The access point's value: the receive rules of its interface. Its calls are the
//! data path's, with its own places.

use crate::{AccessPoint, SupportedFilter};

/// What the access point's interface receives while its rule is set: its
/// BSS by these rules. Its BSSID is its own address
/// . Receiving nothing is the
/// rule's right off ([`ReceiveOff`](crate::ReceiveOff)), no value.
pub struct AccessPointReceive<K> {
    /// The receive rules supported for the access point's interface.
    pub filter: SupportedFilter<K, AccessPoint>,
}

impl<K> Clone for AccessPointReceive<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for AccessPointReceive<K> {}

impl<K> core::fmt::Debug for AccessPointReceive<K> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("AccessPointReceive")
            .field("filter", &self.filter)
            .finish()
    }
}

#[cfg(test)]
mod tests;
