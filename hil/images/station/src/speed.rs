//! Datagrams one way for a while, as fast as they go: what the host's measurement of the link asks.

use embassy_futures::select::{Either, select};
use oer::network::core::{Arrival, Brand, Remote};
use oer::network::wire::address::Ipv4Address;
use oer::time::{Duration, Instant, Timer};
use oer_hil_services_station::{DatagramsMoved, MoveDatagrams, Moved, Way};
use oer_portable_memory_placement::pinned;

use crate::place::{DATAGRAMS, SIZE, Udp};

/// The headers of a datagram in a block: IPv4's without options and UDP's.
const HEADERS: usize = 28;
/// The number at the front of each datagram.
const NUMBER: usize = 4;
/// How long the first of the host's may take, and the blocks that the socket holds ready as it sends: a chain
/// and a half, of the two that the pool has for its datagrams.
const FIRST: Duration = Duration::from_secs(5);
const AHEAD: usize = DATAGRAMS / 4 * 3;

/// A hart's time in its wait for an interrupt since its start; `None` where the image keeps no account.
pub trait Idles {
    fn idle(&self) -> Option<Duration>;
}

impl<F: Fn() -> Option<Duration>> Idles for F {
    fn idle(&self) -> Option<Duration> {
        self()
    }
}

/// The console's hart is the network's too, whose account the answer has.
pub struct NothingBeside;

impl Idles for NothingBeside {
    fn idle(&self) -> Option<Duration> {
        None
    }
}

/// Carry out `asked` over `udp`.
pub async fn moves<B: Brand>(
    udp: &mut Udp<B>,
    asked: MoveDatagrams,
    timer: &impl Timer,
    idles: &impl Idles,
) -> DatagramsMoved {
    let lasts = Duration::from_millis(asked.ms);
    let octets = usize::from(asked.octets);
    if !(NUMBER..=SIZE - HEADERS).contains(&octets) {
        return DatagramsMoved::Unfit;
    }
    match asked.way {
        Way::ToTheHost { address, port } => {
            let remote = Remote {
                address: Ipv4Address::new(address),
                port,
            };
            sends(udp, (remote, octets), lasts, timer, idles, None).await
        }
        Way::Both { address, port } => {
            let remote = Remote {
                address: Ipv4Address::new(address),
                port,
            };
            let meanwhile = Some(Came::default());
            sends(udp, (remote, octets), lasts, timer, idles, meanwhile).await
        }
        Way::FromTheHost => takes(udp, lasts, timer, idles).await,
    }
}

/// The microseconds of `span`, as they go to the host.
pub(crate) fn whole(span: Duration) -> u32 {
    u32::try_from(span.as_micros()).unwrap_or(u32::MAX)
}

/// The two ends of a window: the time, and the hart's wait until then.
struct Window<'a, I> {
    begun: Instant,
    idle: Option<Duration>,
    idles: &'a I,
}

impl<'a, I: Idles> Window<'a, I> {
    fn from(begun: Instant, idles: &'a I) -> Self {
        Self {
            begun,
            idle: idles.idle(),
            idles,
        }
    }

    /// It ends at `now`, with `datagrams` of `octets` in all, the last numbered before `next`.
    fn ends(&self, now: Instant, (datagrams, octets, next): (u32, u32, u32)) -> DatagramsMoved {
        DatagramsMoved::Moved(Moved {
            datagrams,
            octets,
            next,
            us: whole(now.saturating_duration_since(self.begun)),
            idle_us: self
                .idle
                .zip(self.idles.idle())
                .map(|(before, after)| whole(after.saturating_sub(before))),
            beside: None,
            meanwhile: None,
            refused: None,
        })
    }
}

/// Send to `remote` for `lasts`, a datagram as soon as there is a credit for it, and count what comes meanwhile
/// where `meanwhile` asks for it.
async fn sends<B: Brand>(
    udp: &mut Udp<B>,
    (remote, octets): (Remote, usize),
    lasts: Duration,
    timer: &impl Timer,
    idles: &impl Idles,
    mut meanwhile: Option<Came>,
) -> DatagramsMoved {
    udp.reserve_ahead(AHEAD);
    let window = Window::from(timer.now(), idles);
    let mut sent = 0_u32;
    while timer.now().saturating_duration_since(window.begun) < lasts {
        if udp.credit().await.is_err() {
            return DatagramsMoved::Unserved;
        }
        let Ok(mut block) = udp.reserve().await else {
            return DatagramsMoved::Unserved;
        };
        let number = sent.to_be_bytes();
        if let Some(text) = block.space().get_mut(..octets) {
            // Each octet is written, as an application writes its own.
            let [.., last] = number;
            text.fill(last);
            if let Some(front) = text.first_chunk_mut::<NUMBER>() {
                *front = number;
            }
        }
        if block.set_length(octets).is_err() || udp.send(remote, block).is_err() {
            return DatagramsMoved::Unserved;
        }
        sent = sent.saturating_add(1);
        while let Some(arrival) = udp.try_receive() {
            // What the host's side says of ours is not read.
            if let Some(came) = &mut meanwhile {
                came.counts(&arrival);
            }
        }
    }
    udp.reserve_ahead(1);
    let all = u32::try_from(octets)
        .unwrap_or(u32::MAX)
        .saturating_mul(sent);
    match window.ends(timer.now(), (sent, all, sent)) {
        DatagramsMoved::Moved(moved) => DatagramsMoved::Moved(Moved {
            meanwhile: meanwhile.map(|came| came.datagrams),
            ..moved
        }),
        other => other,
    }
}

/// Count what comes for `lasts` from the first datagram on.
async fn takes<B: Brand>(
    udp: &mut Udp<B>,
    lasts: Duration,
    timer: &impl Timer,
    idles: &impl Idles,
) -> DatagramsMoved {
    let mut came = Came::default();
    loop {
        let until = timer.now().saturating_add(FIRST);
        match select(udp.receive(), timer.wait_until(until)).await {
            Either::First(Ok(arrival)) => {
                if came.counts(&arrival) {
                    break;
                }
            }
            Either::First(Err(_)) => return DatagramsMoved::Unserved,
            Either::Second(()) => return DatagramsMoved::NoneCame,
        }
    }
    let window = Window::from(timer.now(), idles);
    pinned!(mut ends = timer.wait_until(window.begun.saturating_add(lasts)));
    loop {
        match select(ends.as_mut(), udp.receive()).await {
            Either::First(()) => break,
            Either::Second(Ok(arrival)) => {
                came.counts(&arrival);
            }
            Either::Second(Err(_)) => return DatagramsMoved::Unserved,
        }
    }
    window.ends(timer.now(), (came.datagrams, came.octets, came.next))
}

/// What came of the host's numbered datagrams.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Came {
    datagrams: u32,
    octets: u32,
    /// The number behind the highest that came.
    next: u32,
}

impl Came {
    /// Whether `arrival` is one of them.
    fn counts<B>(&mut self, arrival: &Arrival<'_, B, SIZE>) -> bool {
        match arrival {
            Arrival::Datagram(datagram) => self.counts_text(datagram.block.octets()),
            Arrival::Undelivered(_) => false,
        }
    }

    fn counts_text(&mut self, text: &[u8]) -> bool {
        let Some(number) = text.first_chunk::<NUMBER>() else {
            return false;
        };
        self.datagrams = self.datagrams.saturating_add(1);
        self.octets = self
            .octets
            .saturating_add(u32::try_from(text.len()).unwrap_or(u32::MAX));
        self.next = self.next.max(u32::from_be_bytes(*number).saturating_add(1));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datagrams_are_counted_with_their_octets_and_the_highest_number() {
        let mut came = Came::default();
        for (number, length) in [(0_u32, 100), (3, 50), (2, 4)] {
            let mut text = [0; 100];
            *text.first_chunk_mut().unwrap() = number.to_be_bytes();
            assert!(came.counts_text(&text[..length]));
        }
        assert!(!came.counts_text(&[0; 3]), "it has no number");
        assert_eq!(
            came,
            Came {
                datagrams: 3,
                octets: 154,
                next: 4
            }
        );
    }
}
