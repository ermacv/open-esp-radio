//! The HIL services the image mounts, and the console's end of the network's
//! wire.

use oer_hil_services_ethernet::{Came, Commander, Frame, Handed, Wire, Work, Worked};
use oer_portable_memory_hand_over::QueueNotify;

use crate::channel::End;
use crate::port::DEPTH;

oer_protocols_hil_agent::image_keys! {
    /// The network image: the base module and the Ethernet service.
    pub(crate) KEYS = [oer_hil_services_ethernet::Request]
}

/// What the image announces in its Hello.
#[cfg(target_arch = "riscv32")]
pub(crate) const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image { keys: KEYS };

/// The console's end of the wire.
pub(crate) struct Host<W: 'static, P: 'static>(pub(crate) End<Frame, Frame, DEPTH, W, P>);

impl<W: QueueNotify, P: QueueNotify> Wire for Host<W, P> {
    fn give(&mut self, frame: &Frame) -> Handed {
        // Between two tasks, and between two harts, a frame goes by value.
        match self.0.try_send(frame.clone()) {
            Ok(()) => Handed::Taken,
            Err(_) => Handed::Full,
        }
    }

    fn take(&mut self, place: &mut Frame) -> Came {
        match self.0.try_receive() {
            Some(frame) => {
                *place = frame;
                Came::Frame
            }
            None => Came::Nothing,
        }
    }
}

/// Who asks the network's side what it counted.
pub(crate) struct Asks<W: 'static, P: 'static>(pub(crate) End<Work, Worked, 1, W, P>);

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
    use oer_protocols_hil_agent::base::Base;
    use oer_protocols_hil_protocol::{Key, Service};

    #[test]
    fn the_image_reports_the_base_module_and_the_ethernet_service() {
        let expected: BTreeSet<Key> = Base::KEYS
            .iter()
            .chain(<oer_hil_services_ethernet::Request as Service>::KEYS)
            .copied()
            .collect();
        let keys: BTreeSet<_> = KEYS.keys().iter().copied().collect();
        assert_eq!(keys, expected);
    }
}
