//! The cold handshake: the MAC is asked, and answers when it is ready.

use oer_portable_machine_mmio::Placement;

use super::Mac;

/// What the MAC answers the cold start's request with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ColdStart {
    /// Not yet ready: it is asked again.
    Pending,
    /// Ready to be configured.
    Ready,
}

impl<P: Placement> Mac<P> {
    /// Ask for the cold start.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::hal_init`, its first edge.
    pub(crate) fn request_cold_start(&mut self) {
        self.cold_handshake.modify_cold_handshake_control(|w| {
            w.set_request();
        });
    }

    /// Read the answer once.
    pub(crate) fn cold_start(&self) -> ColdStart {
        if self.cold_handshake.read_cold_handshake_control().ready() {
            ColdStart::Ready
        } else {
            ColdStart::Pending
        }
    }
}

#[cfg(test)]
mod tests;
