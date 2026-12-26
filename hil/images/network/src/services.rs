//! The HIL services the image mounts, and the console's end of the network's
//! wire.

use core::task::{Context, Poll};

use oer_hil_services_ethernet::{Commander, Frame, Wire, Work, Worked};
use oer_portable_memory_hand_over::QueueNotify;

use crate::cable::Plug;
use crate::channel::End;

oer_protocols_hil_agent::image_keys! {
    /// The network image: the base module and the Ethernet service.
    pub KEYS = [oer_hil_services_ethernet::Request]
}

/// What the image announces in its Hello.
#[cfg(target_arch = "riscv32")]
pub const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Link,
};

/// The console's end of the cable.
pub struct Host<W: 'static, P: 'static>(pub Plug<W, P>);

impl<W: QueueNotify, P: QueueNotify> Wire for Host<W, P> {
    fn coming(&mut self) -> Option<&mut Frame> {
        self.0.out.vacant()
    }

    fn give(&mut self) {
        self.0.out.send();
    }

    fn going(&mut self) -> Option<&Frame> {
        self.0.came.oldest()
    }

    fn poll_going(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        self.0.came.poll_oldest(cx)
    }

    fn taken(&mut self) {
        self.0.came.done();
    }
}

/// Who asks the network's side what it counted.
pub struct Asks<W: 'static, P: 'static>(pub End<Work, Worked, 1, W, P>);

impl<W: QueueNotify, P: QueueNotify> Commander for Asks<W, P> {
    async fn work(&mut self, asked: Work) -> Worked {
        self.0.send(asked).await;
        self.0.receive().await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use oer_protocols_host_link_wire::base::Base;
    use oer_protocols_host_link_wire::{Key, Service};

    #[test]
    fn the_image_reports_the_base_module_and_the_ethernet_service() {
        let expected: BTreeSet<Key> = Base::KEYS
            .iter()
            .chain(oer_protocols_hil_agent::evidence::Evidence::KEYS)
            .chain(<oer_hil_services_ethernet::Request as Service>::KEYS)
            .copied()
            .collect();
        let keys: BTreeSet<_> = KEYS.keys().iter().copied().collect();
        assert_eq!(keys, expected);
    }
}
