//! The network's transmit memory of the model: `MODEL_BUFFERS` buffers
//! whose tickets circulate (`oer-portable-hand-over`'s [`Circulation`]),
//! down with an MSDU's description, up by the port's end alone.

use std::boxed::Box;
use std::vec::Vec;

use oer_portable_hand_over::{
    Circulating, Circulation, CirculationRaise, CirculationReceive, CirculationSend,
    CirculationTake, Ends, Grant, Ticket, Whole,
};
use oer_protocols_ieee80211_contracts_port::HEADROOM;

/// The buffers of the model's transmit memory: the most a circulation's
/// latch holds.
pub const MODEL_BUFFERS: usize = 32;

/// What the network wrote of an MSDU: what goes down with its ticket.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModelMsdu {
    /// The body's length.
    pub len: u16,
    /// The octets the network wrote in front of the body: a data MSDU's
    /// Ethernet header at their end.
    pub front: [u8; HEADROOM],
}

/// A buffer's ticket of the model's memory.
pub type ModelTicket<'id> = Ticket<'id, MODEL_BUFFERS>;

/// The port's end of the memory: the up latch's raiser.
pub type ModelUp<'id> = CirculationRaise<'static, 'id, ModelMsdu, MODEL_BUFFERS>;

/// The data plane's end of the memory: the down queue's receiver.
pub type ModelDown<'id> = CirculationReceive<'static, 'id, ModelMsdu, MODEL_BUFFERS>;

/// The network's memory of one MSDU, by its handle: its buffer's ticket and
/// what the network wrote in it. Neither `Copy` nor `Clone`: one holder.
#[derive(Debug)]
pub struct ModelMemory<'id> {
    ticket: ModelTicket<'id>,
    /// What the network wrote.
    pub msdu: ModelMsdu,
}

/// Two memories are equal when they are the same buffer, written alike.
impl PartialEq for ModelMemory<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id() && self.msdu == other.msdu
    }
}

impl Eq for ModelMemory<'_> {}

impl<'id> ModelMemory<'id> {
    /// The buffer of `ticket`, written as `msdu` says.
    pub const fn new(ticket: ModelTicket<'id>, msdu: ModelMsdu) -> Self {
        Self { ticket, msdu }
    }

    /// The buffer's name: its index among the memory's.
    pub fn id(&self) -> u32 {
        self.ticket.index().to_u32()
    }

    /// The body's length.
    pub const fn len(&self) -> u16 {
        self.msdu.len
    }

    /// Whether the body is empty.
    pub const fn is_empty(&self) -> bool {
        self.msdu.len == 0
    }

    /// The octets in front of the body.
    pub const fn front(&self) -> &[u8; HEADROOM] {
        &self.msdu.front
    }

    /// The ticket and what was written.
    pub fn into_parts(self) -> (ModelTicket<'id>, ModelMsdu) {
        (self.ticket, self.msdu)
    }
}

/// The network's side of the model's memory: its free tickets, the down
/// queue's sender and the up latch's reader, and every buffer that came up,
/// by its name, in order.
pub struct ModelNetwork<'id> {
    free: Vec<Option<ModelTicket<'id>>>,
    send: CirculationSend<'static, 'id, ModelMsdu, MODEL_BUFFERS>,
    take: CirculationTake<'static, 'id, ModelMsdu, MODEL_BUFFERS>,
    came_up: Vec<u32>,
}

/// The three sides of a fresh memory: the network's, the data plane's and
/// the port's.
pub struct ModelMemories<'id> {
    /// The network's side.
    pub network: ModelNetwork<'id>,
    /// The data plane's end.
    pub down: ModelDown<'id>,
    /// The port's end.
    pub up: ModelUp<'id>,
}

/// A fresh memory of the brand `'id`, in a place of its own for the test's
/// life.
pub fn model_memory<'id>(grant: Grant<'id>) -> ModelMemories<'id> {
    // A test's own memory, kept for its process: the place outlives every
    // end it gives.
    let place: &'static mut Circulation<ModelMsdu, MODEL_BUFFERS> =
        Box::leak(Box::new(Circulation::new()));
    let Circulating {
        send,
        receive,
        raise,
        take,
        tickets,
    } = place.split(grant);
    ModelMemories {
        network: ModelNetwork {
            free: tickets.into_iter().map(Some).collect(),
            send,
            take,
            came_up: Vec::new(),
        },
        down: receive,
        up: raise,
    }
}

impl<'id> ModelNetwork<'id> {
    /// Take back what came up.
    fn collect(&mut self) {
        for ticket in self.take.take() {
            self.came_up.push(ticket.index().to_u32());
            let at = ticket.index().get();
            if let Some(slot) = self.free.get_mut(at) {
                *slot = Some(ticket);
            }
        }
    }

    /// The buffer named `id`, written as `msdu`: `None` while it is not
    /// free (lent, or never come up).
    pub fn memory(&mut self, id: u32, msdu: ModelMsdu) -> Option<ModelMemory<'id>> {
        self.collect();
        let at = usize::try_from(id).ok()?;
        let ticket = self.free.get_mut(at)?.take()?;
        Some(ModelMemory::new(ticket, msdu))
    }

    /// The lowest free buffer, written as `msdu`.
    pub fn any(&mut self, msdu: ModelMsdu) -> Option<ModelMemory<'id>> {
        self.collect();
        let ticket = self.free.iter_mut().find_map(Option::take)?;
        Some(ModelMemory::new(ticket, msdu))
    }

    /// Send `memory` down to the data plane. It cannot refuse.
    pub fn send(&mut self, memory: ModelMemory<'id>) {
        let (ticket, msdu) = memory.into_parts();
        self.send.send(ticket, msdu);
    }

    /// The names of every buffer that came up since the memory was made,
    /// in order.
    pub fn came_up(&mut self) -> Vec<u32> {
        self.collect();
        self.came_up.clone()
    }

    /// The names of the buffers free on the network's side.
    pub fn free(&mut self) -> Vec<u32> {
        self.collect();
        self.free
            .iter()
            .filter_map(|ticket| ticket.as_ref().map(|ticket| ticket.index().to_u32()))
            .collect()
    }

    /// The binding's end: it sends nothing down from now on, takes up
    /// what comes up and keeps every buffer for the reunion, with the data
    /// plane's end. The port's end ends with the port.
    pub fn end(self, down: ModelDown<'id>) -> ModelEnded<'id> {
        ModelEnded {
            network: self,
            down,
        }
    }
}

/// The network's side after the binding's end: no sender of its own, the
/// reader of what comes up and the data plane's end, until the reunion.
pub struct ModelEnded<'id> {
    network: ModelNetwork<'id>,
    down: ModelDown<'id>,
}

impl<'id> ModelEnded<'id> {
    /// The names of every buffer that came up since the memory was made,
    /// in order.
    pub fn came_up(&mut self) -> Vec<u32> {
        self.network.came_up()
    }

    /// The reunion, once every buffer is back; the ended side again while
    /// a buffer is still out.
    pub fn whole(mut self) -> Result<Whole<'id>, Self> {
        self.network.collect();
        let Self {
            network:
                ModelNetwork {
                    free,
                    send,
                    take,
                    came_up,
                },
            down,
        } = self;
        match <[ModelTicket<'id>; MODEL_BUFFERS]>::try_from(
            free.into_iter().flatten().collect::<Vec<_>>(),
        ) {
            Ok(tickets) => Ok(Circulation::reunite(
                Ends {
                    send,
                    receive: down,
                    take,
                },
                tickets,
            )),
            Err(back) => {
                let mut free: Vec<_> = (0..MODEL_BUFFERS).map(|_| None).collect();
                for ticket in back {
                    if let Some(slot) = free.get_mut(ticket.index().get()) {
                        *slot = Some(ticket);
                    }
                }
                Err(Self {
                    network: ModelNetwork {
                        free,
                        send,
                        take,
                        came_up,
                    },
                    down,
                })
            }
        }
    }
}

/// Run `body` with the network's side of a fresh memory of its own brand.
#[cfg(test)]
pub(crate) fn with_network(body: impl for<'id> FnOnce(&mut ModelNetwork<'id>)) {
    let future = core::pin::pin!(oer_portable_hand_over::generation(async |grant| {
        let mut memories = model_memory(grant);
        body(&mut memories.network);
    }));
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    assert!(core::future::Future::poll(future, &mut cx).is_ready());
}
