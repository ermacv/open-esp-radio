//! The console's duplex endpoint: one task reads and writes the CDC-ACM
//! FIFOs and waits for the interrupt's events on its static signal.
//!
//! A write fills the IN FIFO while it has room, at most one packet, hands it
//! to the host and waits until the host read it: a new IN-empty event after
//! the hand-over and room in the FIFO. A write that ends on a full packet
//! sends a zero-length packet after it, which ends the host's transfer. A bus
//! reset takes the packet that the host has not read, as it does where the
//! host finds a device that wrote before it was there: the write hands over
//! empty packets until the host reads one, and then that packet again
//! (`HW_S31_USB_BUS_RESET_UNDER_A_STREAM_20261227`). A
//! read takes what the OUT FIFO holds and otherwise waits for the next
//! packet. Events the task took but did not need yet stay in the endpoint,
//! so dropping a pending read or write loses none.

use core::convert::Infallible;
use core::future::poll_fn;
use core::marker::PhantomData;
use core::task::{Context, Poll};

use oer_soc_espressif_family_interrupt_table::signal::{IrqSignal, SignalExecutor};

use oer_portable_values_bounded::Set;
use oer_protocols_host_link_wire::Before;

use oer_ip_espressif_usb_serial_jtag_block::{
    Bus, Event, Fifo, PACKET, Placement, ShutEndpoint, registers::clocks,
};
use oer_portable_machine_mmio::{On, StandsOn};

use crate::device::KeepsOpen;

#[cfg(test)]
mod tests;

/// The console's endpoint over the task's words of the block, woken by the
/// interrupt's signal of executor `E`. It has the guard `G` under which the block's bus clock is open, and ends before
/// it. It stays on the hart of its executor:
///
/// ```compile_fail,E0277
/// use oer_ip_espressif_usb_serial_jtag_block::{Event, Placement};
/// use oer_ip_espressif_usb_serial_jtag_block::registers::clocks::Bus;
/// use oer_soc_espressif_family_drivers_usb_serial_jtag::{Endpoint, device::KeepsOpen};
/// use oer_soc_espressif_family_interrupt_table::signal::{IrqSignal, SignalExecutor};
/// fn other_hart<T: Send>(_: T) {}
/// fn moves<E: SignalExecutor, P: Placement + Send, G>(endpoint: Endpoint<'_, E, P, G>)
/// where
///     P: oer_portable_machine_mmio::StandsOn<Bus, G::Open>,
///     G: KeepsOpen + Send,
///     IrqSignal<E, Event>: Sync,
/// {
///     other_hart(endpoint);
/// }
/// ```
pub struct Endpoint<'d, E: SignalExecutor, P, G: KeepsOpen>
where
    P: Placement + StandsOn<clocks::Bus, G::Open>,
{
    registers: &'d mut ShutEndpoint<P>,
    signal: &'static IrqSignal<E, Event>,
    /// Events taken from the signal and not yet used.
    came: Set<Event>,
    /// What the early writer left to say.
    before: Before,
    /// Not `Send`.
    hart: PhantomData<*const ()>,
    /// The block on the host's bus: it ends behind the endpoint's own end.
    on: G,
}

/// It masks what it enabled. Its handler's line is closed by then.
impl<E: SignalExecutor, P, G: KeepsOpen> Drop for Endpoint<'_, E, P, G>
where
    P: Placement + StandsOn<clocks::Bus, G::Open>,
{
    fn drop(&mut self) {
        self.fifo().mask_events();
    }
}

/// What became of a packet that the host was given.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HandedOver {
    Read,
    /// A bus reset took it.
    Lost,
}

impl<'d, E: SignalExecutor, P, G: KeepsOpen> Endpoint<'d, E, P, G>
where
    P: Placement + StandsOn<clocks::Bus, G::Open>,
{
    /// The endpoint over `registers`, which the interrupt that raises
    /// `signal` wakes: it enables the console's interrupts.
    pub fn new(
        registers: &'d mut ShutEndpoint<P>,
        on: G,
        signal: &'static IrqSignal<E, Event>,
        before: Before,
    ) -> Self {
        Fifo::new(registers.opened(on.open())).enable_events();
        Self {
            registers,
            signal,
            came: Set::EMPTY,
            before,
            hart: PhantomData,
            on,
        }
    }

    /// The guard under which the endpoint works.
    pub const fn on(&self) -> &G {
        &self.on
    }

    fn fifo(&mut self) -> Fifo<On<'_, P>> {
        Fifo::new(self.registers.opened(self.on.open()))
    }

    /// What the early writer lost and the number of the next frame, once: who writes here first
    /// goes on from it.
    pub const fn take_before(&mut self) -> Before {
        core::mem::replace(&mut self.before, Before::NONE)
    }

    /// Moves the events raised so far into the endpoint.
    async fn take_events(&mut self) {
        poll_fn(|cx| match self.signal.take() {
            Ok(events) => {
                self.came = self.came | events;
                Poll::Ready(())
            }
            // Outside the signal's executor nothing can be taken: a combinator with a waker of
            // its own runs on it all the same, and the endpoint is not `Send`.
            Err(_) => again(cx),
        })
        .await;
    }

    /// Waits for one of `events`, then uses up those that came.
    async fn wait(&mut self, events: Set<Event>) -> Set<Event> {
        poll_fn(|cx| {
            loop {
                let came = self.came.intersection(events);
                if !came.is_empty() {
                    self.came = self.came.without(came);
                    return Poll::Ready(came);
                }
                match self.signal.poll_take(cx) {
                    Poll::Ready(events) => self.came = self.came | events,
                    Poll::Pending => return Poll::Pending,
                }
            }
        })
        .await
    }

    /// Hands the IN FIFO to the host and waits until the host read it or a bus reset took it,
    /// one since [`Self::bus_stands`].
    async fn hand_over(&mut self) -> HandedOver {
        // IN-empty is an event: only one after this hand-over completes it.
        self.take_events().await;
        self.came = self.came.without(Event::InEmpty.set());
        self.fifo().send();
        loop {
            let came = self
                .wait(Event::InEmpty.set() | Event::BusReset.set())
                .await;
            // Room tells the host read the packet; the event alone may be
            // the one of an earlier packet that came late.
            if came.contains(Event::InEmpty) && self.fifo().has_room() {
                return HandedOver::Read;
            }
            if came.contains(Event::BusReset) {
                return HandedOver::Lost;
            }
        }
    }

    /// Waits until the host holds the bus in no reset, before the FIFO is given anything: from
    /// here on a reset is an event. Its end is none, so the task asks each round of its
    /// executor; a host holds it for some tens of milliseconds.
    async fn bus_stands(&mut self) {
        self.take_events().await;
        self.came = self.came.without(Event::BusReset.set());
        poll_fn(|cx| match self.fifo().bus() {
            Bus::InReset => again(cx),
            Bus::Stands => Poll::Ready(()),
        })
        .await;
    }

    /// Hands over empty packets until the host reads one: it ends a transfer, and tells after
    /// a bus reset that the host is there and the FIFO has room.
    ///
    /// SOURCE: the register evidence `HW_S31_USB_BUS_RESET_TAKES_THE_PACKET_20261224`.
    async fn hand_over_empty(&mut self) {
        loop {
            self.bus_stands().await;
            if self.hand_over().await == HandedOver::Read {
                return;
            }
        }
    }

    /// Writes all of `bytes`, packet by packet, and returns once the host
    /// read the last one.
    pub async fn send(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut unread = bytes;
        loop {
            self.bus_stands().await;
            let mut rest = unread;
            for _ in 0..PACKET {
                let Some((&byte, tail)) = rest.split_first() else {
                    break;
                };
                if !self.fifo().has_room() {
                    break;
                }
                self.fifo().push(byte);
                rest = tail;
            }
            let packet = unread.len().saturating_sub(rest.len());
            if self.hand_over().await == HandedOver::Lost {
                // The same packet goes again.
                self.hand_over_empty().await;
                continue;
            }
            unread = rest;
            if unread.is_empty() {
                if packet == PACKET {
                    // A full packet leaves the host's transfer open.
                    self.hand_over_empty().await;
                }
                return;
            }
        }
    }

    /// What the host sent next, as the part of `place` it fills: what the OUT
    /// FIFO holds, or with nothing there the next packet. It is empty only for an
    /// empty `place`, and a read dropped before its end has taken nothing.
    pub async fn receive<'p>(&mut self, place: &'p mut [u8]) -> &'p [u8] {
        if place.is_empty() {
            return &[];
        }
        loop {
            let length = self.drain(place);
            if length > 0 {
                return place.get(..length).unwrap_or(&[]);
            }
            self.wait(Event::OutReceived.set()).await;
        }
    }

    /// Takes what the OUT FIFO holds, up to `buffer`'s length.
    fn drain(&mut self, buffer: &mut [u8]) -> usize {
        let mut length = 0_usize;
        for slot in buffer.iter_mut() {
            if !self.fifo().has_data() {
                break;
            }
            *slot = self.fifo().pop();
            length = length.saturating_add(1);
        }
        length
    }
}

/// The task is polled again in its executor's next round.
fn again<T>(cx: &Context<'_>) -> Poll<T> {
    cx.waker().wake_by_ref();
    Poll::Pending
}

impl<E: SignalExecutor, P, G: KeepsOpen> embedded_io_async::ErrorType for Endpoint<'_, E, P, G>
where
    P: Placement + StandsOn<clocks::Bus, G::Open>,
{
    type Error = Infallible;
}

impl<E: SignalExecutor, P, G: KeepsOpen> embedded_io_async::Write for Endpoint<'_, E, P, G>
where
    P: Placement + StandsOn<clocks::Bus, G::Open>,
{
    /// As [`Endpoint::send`]: all of `buffer`.
    async fn write(&mut self, buffer: &[u8]) -> Result<usize, Infallible> {
        self.send(buffer).await;
        Ok(buffer.len())
    }

    /// Every write already waited for the host.
    async fn flush(&mut self) -> Result<(), Infallible> {
        Ok(())
    }
}

impl<E: SignalExecutor, P, G: KeepsOpen> embedded_io_async::Read for Endpoint<'_, E, P, G>
where
    P: Placement + StandsOn<clocks::Bus, G::Open>,
{
    /// As [`Endpoint::receive`].
    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Infallible> {
        Ok(self.receive(buffer).await.len())
    }
}
