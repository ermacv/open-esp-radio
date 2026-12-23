//! The console's duplex endpoint: one task reads and writes the CDC-ACM
//! FIFOs and waits for the interrupt's events on its static signal.
//!
//! A write fills the IN FIFO while it has room, at most one packet, hands it
//! to the host and waits until the host read it: a new IN-empty event after
//! the hand-over and room in the FIFO. A write that ends on a full packet
//! sends a zero-length packet after it, which ends the host's transfer. A
//! read takes what the OUT FIFO holds and otherwise waits for the next
//! packet. Events the task took but did not need yet stay in the endpoint,
//! so dropping a pending read or write loses none.

use core::convert::Infallible;
use core::future::poll_fn;
use core::task::{Context, Poll};

use oer_soc_espressif_family_interrupt_table::EventAuthority;
use oer_soc_espressif_family_interrupt_table::signal::{IrqSignal, SignalExecutor};

use crate::{EndpointRegisters, IN_EMPTY, OUT_RECEIVED, PACKET};

#[cfg(test)]
mod tests;

/// The console's endpoint over the task's registers `R`, woken by the
/// interrupt's signal of executor `E`.
pub struct Endpoint<E: SignalExecutor, R> {
    registers: R,
    signal: &'static IrqSignal<E>,
    /// Facts taken from the signal and not yet used.
    facts: u32,
}

impl<E: SignalExecutor, R: EndpointRegisters> Endpoint<E, R> {
    /// The endpoint over `registers`, which the interrupt that raises
    /// `signal` wakes: it enables both console interrupts with the part's
    /// binding or silence proof.
    pub fn new(
        mut registers: R,
        signal: &'static IrqSignal<E>,
        authority: &impl EventAuthority<R::Interrupt>,
    ) -> Self {
        registers.enable_events(authority);
        Self {
            registers,
            signal,
            facts: 0,
        }
    }

    /// Moves the facts raised so far into the endpoint.
    async fn take_facts(&mut self) {
        poll_fn(|cx| match self.signal.take() {
            Ok(facts) => {
                self.facts |= facts;
                Poll::Ready(())
            }
            Err(_) => elsewhere(cx),
        })
        .await;
    }

    /// Waits for `fact`, then uses it up.
    async fn wait(&mut self, fact: u32) {
        poll_fn(|cx| {
            loop {
                if self.facts & fact != 0 {
                    self.facts &= !fact;
                    return Poll::Ready(());
                }
                match self.signal.poll_take(cx) {
                    Poll::Ready(Ok(facts)) => self.facts |= facts,
                    Poll::Ready(Err(_)) => return elsewhere(cx),
                    Poll::Pending => return Poll::Pending,
                }
            }
        })
        .await;
    }

    /// Hands the IN FIFO to the host and waits until the host read it.
    async fn hand_over(&mut self) {
        // IN-empty is an event: only one after this hand-over completes it.
        self.take_facts().await;
        self.facts &= !IN_EMPTY;
        self.registers.send();
        loop {
            self.wait(IN_EMPTY).await;
            // Room tells the host read the packet; the event alone may be
            // the one of an earlier packet that came late.
            if self.registers.has_room() {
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
        let mut rest = bytes;
        loop {
            let mut packet = 0;
            while packet < PACKET
                && self.registers.has_room()
                && let Some((&byte, tail)) = rest.split_first()
            {
                self.registers.push(byte);
                rest = tail;
                packet += 1;
            }
            self.hand_over().await;
            if rest.is_empty() {
                if packet == PACKET {
                    // A full packet leaves the host's transfer open.
                    self.hand_over().await;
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
            self.wait(OUT_RECEIVED).await;
        }
    }

    /// Takes what the OUT FIFO holds, up to `buffer`'s length.
    fn drain(&mut self, buffer: &mut [u8]) -> usize {
        let mut length = 0;
        for slot in buffer.iter_mut() {
            if !self.registers.has_data() {
                break;
            }
            *slot = self.registers.pop();
            length += 1;
        }
        length
    }
}

/// A poll outside the signal's executor, where the signal can neither be read nor
/// name who is to be woken. The task is woken at once and asks again, as a timer's
/// does. It does not spin on a level above the application's: the chip's endpoint is
/// not `Send`, and what goes to a level's task or to another hart is. What is left is
/// a combinator with a waker of its own on the endpoint's own executor, whose next
/// poll by its task registers.
fn elsewhere(cx: &Context<'_>) -> Poll<()> {
    cx.waker().wake_by_ref();
    Poll::Pending
}

impl<E: SignalExecutor, R> embedded_io_async::ErrorType for Endpoint<E, R> {
    type Error = Infallible;
}

impl<E: SignalExecutor, R: EndpointRegisters> embedded_io_async::Write for Endpoint<E, R> {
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

impl<E: SignalExecutor, R: EndpointRegisters> embedded_io_async::Read for Endpoint<E, R> {
    /// As [`Endpoint::receive`].
    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Infallible> {
        Ok(self.receive(buffer).await.len())
    }
}
