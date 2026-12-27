//! What a service tells applications of the interface's address.

use core::future::poll_fn;

use oer_protocols_network_core::Configuration;

use crate::boundary::Latest;

/// Where a service says the interface's address at the end of every turn that
/// changed it ([`Core::configuration_changes`]). The network's end says that the address is gone, and
/// its next run says one again; the service's drop ends the watch for good.
///
/// [`Core::configuration_changes`]: oer_protocols_network_core::Core::configuration_changes
pub struct ConfigurationWatch {
    /// `None` while the network is ended, as the lease goes with it.
    latest: Latest<Option<Configuration>>,
}

impl ConfigurationWatch {
    /// No service says anything here.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            latest: Latest::new(None),
        }
    }

    /// The service's end, which says `first`, and the reader's.
    pub(crate) fn begin(&mut self, first: Configuration) -> (Says<'_>, Watch<'_>) {
        *self = Self::new();
        let latest = &self.latest;
        latest.say(Some(first));
        (Says { latest }, Watch { latest })
    }
}

impl Default for ConfigurationWatch {
    fn default() -> Self {
        Self::new()
    }
}

/// The service's end of a watch. It ends the watch when it goes.
pub(crate) struct Says<'a> {
    latest: &'a Latest<Option<Configuration>>,
}

impl Says<'_> {
    pub(crate) fn say(&self, configuration: Configuration) {
        self.latest.say(Some(configuration));
    }

    pub(crate) fn gone(&self) {
        self.latest.say(None);
    }
}

impl Drop for Says<'_> {
    fn drop(&mut self) {
        self.gone();
    }
}

/// The interface's address as its service last said it.
pub struct Watch<'a> {
    latest: &'a Latest<Option<Configuration>>,
}

impl Watch<'_> {
    /// The address now, its version and its lease; `None` once the network ended, and
    /// until its next run.
    #[must_use]
    pub fn read(&self) -> Option<Configuration> {
        self.latest.read()
    }

    /// Wait until something was said since this was last asked, the first word
    /// among it: the address, or `None` at once while the network is ended.
    pub async fn changed(&mut self) -> Option<Configuration> {
        poll_fn(|cx| self.latest.poll_said(cx)).await;
        let said = self.latest.read();
        if said.is_some() {
            self.latest.heard();
        }
        said
    }
}
