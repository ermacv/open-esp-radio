//! The network that is called and answers at once, and its cases.

use oer_protocols_ieee80211_contracts_lower_mac::SupportedChannel;
use oer_soc_espressif_esp32s31_ieee80211::{CHAIN, RING};

use crate::cases::around::{Does, Network, Takes};
use crate::cases::{OfTheLife, Played, Way, play};
use crate::port::{Caps, ChipPort};
use crate::radio::Session;
use crate::role::CLIENTS;
use crate::ways::{Axis, asked, cases, clients, frames, grows, of_clients};

/// The case that the evaluator asks for.
pub(crate) fn run<'id>(
    port: &mut ChipPort<'_, 'id>,
    life: OfTheLife<'id>,
    session: Session<'_>,
    channel: SupportedChannel<Caps>,
) -> ! {
    let (way, linked) = asked(&WAYS, &GROWS, &MAKES);
    let does = match way {
        Way::Relayed => Does::Relays,
        Way::HomeLate => Does::Keeps,
        Way::Nothing | Way::Received(_) | Way::Behind | Way::Sent | Way::SentTogether(_) => {
            Does::Reads
        }
    };
    let network = &mut Network::new(does, way.octets());
    play(port, life, (session, channel), network, (way, linked))
}

impl Played for Network {
    fn waits(&mut self, frames: u16) {
        self.own += frames;
        self.raises(1);
    }
    fn takes(&mut self, takes: Takes) {
        self.takes = takes;
    }
    fn lets_go(&mut self) {
        if self.kept.len() > 1 {
            drop(self.kept.pop_front());
        }
    }
    fn heard(&self) -> u32 {
        self.heard
    }
    fn is_done(&self) -> bool {
        self.own == 0 && self.held.is_empty()
    }
}

cases! {
    port_nothing: Way::Nothing, 1, 1_u16;
    port_received_1: Way::Received(1), 1, 1_u16;
    port_received_4_at_once: Way::Received(4), 1, 4_u16;
    port_received_8_at_once: Way::Received(8), 1, 8_u16;
    port_received_12_at_once: Way::Received(12), 1, 12_u16;
    port_received_16_at_once: Way::Received(16), 1, 16_u16;
    port_received_8_with_15_clients: Way::Received(8), 15, 8_u16;
    port_received_and_home_late: Way::HomeLate, 1, 1_u16;
    port_received_by_a_network_behind: Way::Behind, 1, 1_u16;
    port_relayed: Way::Relayed, 2, 1_u16;
    port_sent_1: Way::Sent, 2, 1_u16;
    port_sent_4_at_once: Way::SentTogether(4), 2, 4_u16;
    port_sent_8_at_once: Way::SentTogether(8), 2, 8_u16;
    port_sent_32_at_once: Way::SentTogether(32), 2, 32_u16;
    port_sent_32_with_15_clients: Way::SentTogether(32), 15, 32_u16;
}

/// As many as one interrupt is let wait for here, and as one aggregate may have.
const RECEIVED: Axis = Axis::of(frames, RING / 2, &[1, 4, 8, 16]);
const SENT: Axis = Axis::of(frames, CHAIN, &[1, 4, 8, 32]);

grows! {
    port_received: of_clients(CLIENTS), RECEIVED => |clients, frames| (Way::Received(frames as u16), clients as u8);
    port_sent_together: Axis::of(clients, CLIENTS, &[2, 4, 8, 15]), SENT
        => |clients, frames| (Way::SentTogether(frames as u16), clients as u8);
}
