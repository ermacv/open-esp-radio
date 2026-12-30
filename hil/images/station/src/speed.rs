//! Datagrams one way for a while, as fast as they go: what the host's measurement of the link asks.

use embassy_futures::select::{Either, select};
use heapless::Deque;
use oer::network::core::{Arrival, Brand, Remote};
use oer::network::runtime::Observer;
use oer::network::runtime::{Connection, Said};
use oer::network::wire::address::Ipv4Address;
use oer::time::{Duration, Instant, Timer};
use oer_hil_services_station::{
    DatagramsMoved, MoveDatagrams, MoveStream, Moved, Spent, StreamMoved, StreamWay, Streamed,
    Text, Way,
};
use oer_portable_memory_placement::pinned;

use crate::echo::soon;
use crate::place::{AHEAD, CREDITS, SIZE, Udp};

/// The headers of a datagram in a block: IPv4's without options and UDP's.
const HEADERS: usize = 28;
/// The number at the front of each datagram.
const NUMBER: usize = 4;
/// How long the first of the host's may take.
const FIRST: Duration = Duration::from_secs(5);

/// The end of each fourth command is waited for: they end in their order.
const EACH: u32 = 4;

/// A hart's time in its wait for an interrupt since its start; `None` where the image keeps no account.
pub trait Idles {
    fn idle(&self) -> Option<Duration>;
    /// A window of its account begins.
    fn begins(&mut self) {}
    /// MEASURE (770/10): the same of the network's own hart, and what it did.
    fn begin_here(&self) {}
    /// MEASURE (770/18): write all of `to`, as `how` says; and the lines claimed so far.
    fn writes(&self, to: &mut [u8], _how: Text, with: u8) {
        to.fill(with);
    }
    fn claimed(&self) -> u32 {
        0
    }
    fn counted_here(&self) -> Option<Spent> {
        None
    }
    /// What the hart did since the window began, of an image that counts it.
    fn spent(&mut self) -> Option<Spent> {
        None
    }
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
            let pace = Pace::of(asked.kbit_per_s, octets);
            sends(
                udp,
                (remote, octets),
                (lasts, pace, asked.text),
                timer,
                idles,
                None,
            )
            .await
        }
        Way::Both { address, port } => {
            let remote = Remote {
                address: Ipv4Address::new(address),
                port,
            };
            let meanwhile = Some(Came::default());
            let pace = Pace::of(asked.kbit_per_s, octets);
            sends(
                udp,
                (remote, octets),
                (lasts, pace, asked.text),
                timer,
                idles,
                meanwhile,
            )
            .await
        }
        Way::FromTheHost => takes(udp, lasts, timer, idles).await,
        Way::Computes { times } => computes(udp, (lasts, times), timer, idles).await,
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
    claimed: u32,
    idles: &'a I,
}

impl<'a, I: Idles> Window<'a, I> {
    fn from(begun: Instant, idles: &'a I) -> Self {
        idles.begin_here();
        Self {
            begun,
            idle: idles.idle(),
            claimed: idles.claimed(),
            idles,
        }
    }

    /// It ends at `now`, with `octets` of a stream.
    fn streamed(&self, now: Instant, octets: u32) -> Streamed {
        Streamed {
            octets,
            us: whole(now.saturating_duration_since(self.begun)),
            idle_us: self.waited(),
            beside: None,
            refused: None,
            spent: self.counted(now),
            claimed: self.idles.claimed().wrapping_sub(self.claimed),
        }
    }

    /// MEASURE (770/10).
    fn counted(&self, now: Instant) -> Option<Spent> {
        self.idles.counted_here().map(|spent| Spent {
            us: whole(now.saturating_duration_since(self.begun)),
            idle_us: self.waited().unwrap_or(0),
            ..spent
        })
    }

    /// How long the hart waited since the window began.
    fn waited(&self) -> Option<u32> {
        let now = self.idles.idle();
        self.idle
            .zip(now)
            .map(|(before, after)| whole(after.saturating_sub(before)))
    }

    /// It ends at `now`, with `datagrams` of `octets` in all, the last numbered before `next`.
    fn ends(&self, now: Instant, (datagrams, octets, next): (u32, u32, u32)) -> DatagramsMoved {
        DatagramsMoved::Moved(Moved {
            datagrams,
            octets,
            next,
            us: whole(now.saturating_duration_since(self.begun)),
            idle_us: self.waited(),
            beside: None,
            meanwhile: None,
            refused: None,
            spent: self.counted(now),
            claimed: self.idles.claimed().wrapping_sub(self.claimed),
        })
    }
}

/// How the device's datagrams follow one another.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Pace {
    Full,
    /// One of them each such time, those that are late at once.
    Every(Duration),
}

impl Pace {
    /// That of `kbit_per_s` in texts of `octets`; none, or none at all, is as fast as they go.
    fn of(kbit_per_s: Option<u32>, octets: usize) -> Self {
        let bits = u64::try_from(octets).unwrap_or(u64::MAX).saturating_mul(8);
        // Bits over thousands of bits a second are milliseconds.
        kbit_per_s
            .and_then(|rate| bits.saturating_mul(1_000).checked_div(rate.into()))
            .map_or(Self::Full, |us| Self::Every(Duration::from_micros(us)))
    }
}

/// Send to `remote` for `lasts`, a datagram as soon as there is a credit for it, and count what comes meanwhile
/// where `meanwhile` asks for it.
async fn sends<B: Brand>(
    udp: &mut Udp<B>,
    (remote, octets): (Remote, usize),
    (lasts, pace, how): (Duration, Pace, Text),
    timer: &impl Timer,
    idles: &impl Idles,
    mut meanwhile: Option<Came>,
) -> DatagramsMoved {
    udp.reserve_ahead(AHEAD);
    let window = Window::from(timer.now(), idles);
    let mut sent = 0_u32;
    let mut under_way = Deque::<Observer<'static>, { CREDITS / EACH as usize }>::new();
    loop {
        let goes = timer.now().saturating_duration_since(window.begun);
        if goes >= lasts {
            break;
        }
        if let Pace::Every(period) = pace
            && let Some(early) = period
                .checked_mul(sent.into())
                .and_then(|due| due.checked_sub(goes))
                .filter(|early| !early.is_zero())
        {
            // What comes is taken meanwhile: the socket holds no more than its datagrams.
            let until = timer.now().saturating_add(early);
            match select(timer.wait_until(until), udp.receive()).await {
                Either::First(()) => {}
                Either::Second(Ok(arrival)) => {
                    if let Some(came) = &mut meanwhile {
                        came.counts(&arrival);
                    }
                }
                Either::Second(Err(_)) => return DatagramsMoved::Unserved,
            }
            continue;
        }
        if let Some(came) = &mut meanwhile {
            // What comes is read while a command of ours is waited for: the air may take many milliseconds for
            // it, in which more comes than the socket holds.
            if under_way.is_full()
                && let Some(mut oldest) = under_way.pop_front()
            {
                let read = match select(oldest.finished(), udp.receive()).await {
                    Either::First(()) => None,
                    Either::Second(Ok(arrival)) => Some(arrival),
                    Either::Second(Err(_)) => return DatagramsMoved::Unserved,
                };
                if let Some(arrival) = read {
                    came.counts(&arrival);
                    // Its place is the one that it left.
                    if under_way.push_front(oldest).is_err() {
                        return DatagramsMoved::Unserved;
                    }
                    continue;
                }
            }
        }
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
            idles.writes(text, how, last);
            if let Some(front) = text.first_chunk_mut::<NUMBER>() {
                *front = number;
            }
        }
        if block.set_length(octets).is_err() {
            return DatagramsMoved::Unserved;
        }
        let Ok(ends) = udp.send(remote, block) else {
            return DatagramsMoved::Unserved;
        };
        if meanwhile.is_some() && sent.is_multiple_of(EACH) && under_way.push_back(ends).is_err() {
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

/// The text of a segment that fills an Ethernet's packet.
const TEXT: usize = 1_460;

/// Have `connection` go one way, as `asked`, to its end.
pub async fn streams<B>(
    mut connection: Connection<'_, '_, '_, B, SIZE>,
    asked: MoveStream,
    timer: &impl Timer,
    idles: &impl Idles,
) -> StreamMoved {
    let window = Window::from(timer.now(), idles);
    let (mut writer, mut reader) = connection.halves();
    let mut octets = 0_u32;
    if let StreamWay::ToTheHost { ms } = asked.way {
        let lasts = Duration::from_millis(ms);
        let mut last = 0_u8;
        while timer.now().saturating_duration_since(window.begun) < lasts {
            let Some(Ok(mut room)) = soon(timer, writer.reserve()).await else {
                return StreamMoved::Cut { octets };
            };
            // Each octet is written, as an application writes its own.
            last = last.wrapping_add(1);
            if let Some(text) = room.space().get_mut(..TEXT) {
                idles.writes(text, asked.text, last);
            }
            if room.set_length(TEXT).is_err() || room.send().is_err() {
                return StreamMoved::Cut { octets };
            }
            octets = octets.saturating_add(1_460);
        }
    }
    writer.finish();
    loop {
        match soon(timer, reader.received()).await {
            Some(Said::Text(text)) => {
                let more = u32::try_from(text.octets().len()).unwrap_or(u32::MAX);
                octets = octets.saturating_add(more);
            }
            // The host ends its stream behind the last octet of ours.
            Some(Said::Finished) => break,
            Some(Said::Ended(_) | Said::Gone) | None => return StreamMoved::Cut { octets },
        }
    }
    let streamed = window.streamed(timer.now(), octets);
    // The connection ends by itself, or its peer would be reset.
    while let Some(Said::Text(_) | Said::Finished) = soon(timer, reader.received()).await {}
    StreamMoved::Moved(streamed)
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

/// So many `times` compute for `each`, and then count what comes for as long.
async fn computes<B: Brand>(
    udp: &mut Udp<B>,
    (each, times): (Duration, u8),
    timer: &impl Timer,
    idles: &impl Idles,
) -> DatagramsMoved {
    let mut came = Came::default();
    let window = Window::from(timer.now(), idles);
    for _ in 0..times {
        let begun = timer.now();
        // It reads the clock and goes on, as a program that computes: nobody of its level runs.
        while timer.now().saturating_duration_since(begun) < each {}
        pinned!(mut ends = timer.wait_until(timer.now().saturating_add(each)));
        loop {
            match select(ends.as_mut(), udp.receive()).await {
                Either::First(()) => break,
                Either::Second(Ok(arrival)) => {
                    came.counts(&arrival);
                }
                Either::Second(Err(_)) => return DatagramsMoved::Unserved,
            }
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
    fn a_rate_is_a_time_between_two_datagrams() {
        assert_eq!(Pace::of(None, 1_472), Pace::Full);
        // 11 776 bits at 40 Mbit/s.
        let expected = Pace::Every(Duration::from_micros(294));
        assert_eq!(Pace::of(Some(40_000), 1_472), expected);
        assert_eq!(Pace::of(Some(0), 1_472), Pace::Full);
    }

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
