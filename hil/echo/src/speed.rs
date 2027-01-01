//! Datagrams one way for a while, as fast as they go: what the host's measurement of the link asks.

use core::future::poll_fn;
use core::task::Poll;

use embassy_futures::select::{Either, select};
use heapless::Deque;
use oer::network::core::{Arrival, Brand, Remote};
use oer::network::runtime::Observer;
use oer::network::runtime::{Connection, Said};
use oer::network::wire::address::Ipv4Address;
use oer::time::{Clock, Duration, Instant, Timer};
/// What a hart's account is told by.
pub use oer_hil_services_link::{Bus, Spent, Work};
use oer_hil_services_link::{
    DatagramsMoved, Host, MoveDatagrams, MoveStream, Moved, Others, StreamMoved, StreamWay,
    Streamed, Way,
};
use oer_portable_memory_placement::pinned;

use crate::echo::{Gone, soon};
use crate::radio::Udp;
use oer_hil_plan::radio::{AHEAD, CREDITS, SIZE};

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
    /// MEASURE (764/10): the same of the network's own hart, and what it did, but for its buses.
    fn begins_here(&self) {}
    fn spent_here(&self) -> Option<Spent> {
        None
    }
    /// MEASURE (764/10): hart 1's buses, which the console's hart reads: of its code and of its data.
    fn buses_of_hart_1(&self) -> Option<[Bus; 2]> {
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

/// An edge of a window of a hart's account; the end with the microseconds of the window.
pub enum Edge {
    Begins,
    Ends(u32),
}

/// The one hart, which is the console's and the network's, by its account, which the function asks at each edge: at an end it
/// says what the hart did since the window began ([`spent_of!`](crate::spent_of)).
pub struct WholeHart<C, F> {
    account: F,
    clock: C,
    begun: Instant,
}

impl<C: Clock, F: FnMut(Edge) -> Option<Spent>> WholeHart<C, F> {
    pub fn over(clock: C, account: F) -> Self {
        Self {
            account,
            begun: clock.now(),
            clock,
        }
    }
}

impl<C: Clock, F: FnMut(Edge) -> Option<Spent>> Idles for WholeHart<C, F> {
    /// The hart is the network's too, whose account the answer has.
    fn idle(&self) -> Option<Duration> {
        None
    }

    fn begins(&mut self) {
        self.begun = self.clock.now();
        (self.account)(Edge::Begins);
    }

    fn spent(&mut self) -> Option<Spent> {
        let us = whole(self.clock.now().saturating_duration_since(self.begun));
        (self.account)(Edge::Ends(us))
    }
}

/// What a hart's window of so many microseconds says, in the words of the link's service. A macro, for the window's type is the
/// chip's, which an image's start alone names.
#[macro_export]
macro_rules! spent_of {
    ($spent:expr, $us:expr) => {{
        let spent = $spent;
        macro_rules! work {
            ($work:expr, $entries:expr) => {
                $crate::speed::Work {
                    cycles: $work.cycles.count(),
                    instructions: $work.instructions.count(),
                    entries: $entries,
                }
            };
        }
        macro_rules! bus {
            ($bus:expr) => {
                $crate::speed::Bus {
                    lines_filled: $bus.lines_filled,
                    cycles_waited: $bus.waited.count(),
                    overflowed: $bus.overflowed,
                }
            };
        }
        $crate::speed::Spent {
            us: $us,
            idle_us: $crate::speed::whole(spent.idle),
            all: work!(spent.all, 0),
            level: work!(spent.level.work, spent.level.entries),
            handlers: work!(spent.handlers.work, spent.handlers.entries),
            code: bus!(spent.code),
            data: bus!(spent.data),
        }
    }};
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
            sends(udp, (remote, octets), (lasts, pace), timer, idles, None).await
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
                (lasts, pace),
                timer,
                idles,
                meanwhile,
            )
            .await
        }
        Way::FromTheHost => takes(udp, lasts, timer, idles, &mut Came::default()).await,
        Way::Computes { times } => computes(udp, (lasts, times), timer, idles).await,
        Way::ToTwo { hosts } => {
            let hosts = hosts.map(|Host { address, port }| Remote {
                address: Ipv4Address::new(address),
                port,
            });
            sends_to_two(udp, (hosts, octets), lasts, timer, idles).await
        }
        Way::ToAll { first, hosts } => {
            let pace = Pace::of(asked.kbit_per_s, octets);
            let all = All {
                first: Ipv4Address::new(first.address),
                port: first.port,
                hosts,
            };
            sends(udp, (all, octets), (lasts, pace), timer, idles, None).await
        }
        Way::FromTwo { second } => {
            let mut two = OfTwo {
                second: Ipv4Address::new(second),
                came: [Came::default(); 2],
            };
            takes(udp, lasts, timer, idles, &mut two).await
        }
    }
}

/// The microseconds of `span`, as they go to the host.
pub fn whole(span: Duration) -> u32 {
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
        idles.begins_here();
        Self {
            begun,
            idle: idles.idle(),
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
            spent: None,
            of_hart_1: self.of_hart_1(now),
        }
    }

    /// MEASURE (764/10).
    fn of_hart_1(&self, now: Instant) -> Option<Spent> {
        self.idles.spent_here().map(|spent| Spent {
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
            others: Others::None,
            refused: None,
            spent: None,
            of_hart_1: self.of_hart_1(now),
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

/// Whom a datagram of a number goes to.
trait To {
    fn of(&self, number: u32) -> Remote;
}

impl To for Remote {
    fn of(&self, _: u32) -> Remote {
        *self
    }
}

/// So many hosts at addresses one behind the other, each in its turn.
struct All {
    first: Ipv4Address,
    port: u16,
    hosts: u8,
}

impl To for All {
    fn of(&self, number: u32) -> Remote {
        let turn = number.checked_rem(self.hosts.into()).unwrap_or(0);
        let address = u32::from_be_bytes(self.first.octets()).wrapping_add(turn);
        Remote {
            address: Ipv4Address::new(address.to_be_bytes()),
            port: self.port,
        }
    }
}

/// Send `to` its remotes for `lasts`, a datagram as soon as there is a credit for it, and count what comes meanwhile
/// where `meanwhile` asks for it.
async fn sends<B: Brand>(
    udp: &mut Udp<B>,
    (to, octets): (impl To, usize),
    (lasts, pace): (Duration, Pace),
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
        let Ok(ends) = numbered(udp, to.of(sent), (sent, octets)).await else {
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
            others: meanwhile.map_or(Others::None, |came| Others::Meanwhile(came.datagrams)),
            ..moved
        }),
        other => other,
    }
}

/// Send `remote` the datagram of this number, of so many octets, as soon as there is a credit for it.
async fn numbered<B: Brand>(
    udp: &mut Udp<B>,
    remote: Remote,
    (number, octets): (u32, usize),
) -> Result<Observer<'static>, Gone> {
    udp.credit().await.map_err(|_| Gone)?;
    let mut block = udp.reserve().await.map_err(|_| Gone)?;
    let number = number.to_be_bytes();
    if let Some(text) = block.space().get_mut(..octets) {
        // Each octet is written, as an application writes its own.
        let [.., last] = number;
        text.fill(last);
        if let Some(front) = text.first_chunk_mut::<NUMBER>() {
            *front = number;
        }
    }
    block.set_length(octets).map_err(|_| Gone)?;
    udp.send(remote, block).map_err(|_| Gone)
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
                text.fill(last);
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

/// Who counts what comes.
trait Counts {
    /// Whether `arrival` is one of the hosts' datagrams.
    fn counts<B>(&mut self, arrival: &Arrival<'_, B, SIZE>) -> bool;
    /// What came: the first host's, and the second's where there are two.
    fn told(&self) -> (Came, Option<Came>);
}

impl Counts for Came {
    fn counts<B>(&mut self, arrival: &Arrival<'_, B, SIZE>) -> bool {
        self.counts(arrival)
    }

    fn told(&self) -> (Self, Option<Self>) {
        (*self, None)
    }
}

/// Those of two hosts apart.
struct OfTwo {
    second: Ipv4Address,
    came: [Came; 2],
}

impl Counts for OfTwo {
    fn counts<B>(&mut self, arrival: &Arrival<'_, B, SIZE>) -> bool {
        let Arrival::Datagram(datagram) = arrival else {
            return false;
        };
        let [first, second] = &mut self.came;
        let came = if datagram.remote.address == self.second {
            second
        } else {
            first
        };
        came.counts(arrival)
    }

    fn told(&self) -> (Came, Option<Came>) {
        let [first, second] = self.came;
        (first, Some(second))
    }
}

/// Count what comes for `lasts` from the first datagram on.
async fn takes<B: Brand>(
    udp: &mut Udp<B>,
    lasts: Duration,
    timer: &impl Timer,
    idles: &impl Idles,
    came: &mut impl Counts,
) -> DatagramsMoved {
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
    let (first, second) = came.told();
    of_two(
        window.ends(timer.now(), (first.datagrams, first.octets, first.next)),
        second,
    )
}

/// The same answer with what was the `second` host's.
fn of_two(moved: DatagramsMoved, second: Option<Came>) -> DatagramsMoved {
    match moved {
        DatagramsMoved::Moved(moved) => DatagramsMoved::Moved(Moved {
            others: second.map_or(Others::None, |came| Others::Second {
                datagrams: came.datagrams,
                next: came.next,
            }),
            ..moved
        }),
        other => other,
    }
}

/// The ends of one of two hosts' commands that are waited for: with their [`EACH`] they are half of the credits, so that
/// neither host's air holds the other's datagrams.
const OF_ONE: usize = CREDITS / 2 / EACH as usize;

/// Ready whenever it is asked: beside another future it asks whether that one is.
fn at_once() -> impl Future<Output = ()> {
    poll_fn(|_| Poll::Ready(()))
}

/// Send to two hosts for `lasts`, to each a datagram as soon as one of its own is done with.
async fn sends_to_two<B: Brand>(
    udp: &mut Udp<B>,
    (hosts, octets): ([Remote; 2], usize),
    lasts: Duration,
    timer: &impl Timer,
    idles: &impl Idles,
) -> DatagramsMoved {
    udp.reserve_ahead(AHEAD);
    let window = Window::from(timer.now(), idles);
    let mut sent = [0_u32; 2];
    let mut under_way = [const { Deque::<Observer<'static>, OF_ONE>::new() }; 2];
    while timer.now().saturating_duration_since(window.begun) < lasts {
        for ((remote, sent), under_way) in hosts.iter().zip(&mut sent).zip(&mut under_way) {
            if under_way.is_full()
                && let Some(mut oldest) = under_way.pop_front()
                && let Either::Second(()) = select(oldest.finished(), at_once()).await
            {
                // Its air is full: the other's turn. It has the place that it left.
                if under_way.push_front(oldest).is_err() {
                    return DatagramsMoved::Unserved;
                }
                continue;
            }
            let Ok(ends) = numbered(udp, *remote, (*sent, octets)).await else {
                return DatagramsMoved::Unserved;
            };
            if sent.is_multiple_of(EACH) && under_way.push_back(ends).is_err() {
                return DatagramsMoved::Unserved;
            }
            *sent = sent.saturating_add(1);
        }
        while udp.try_receive().is_some() {}
        let [first, second] = &mut under_way;
        if first.is_full()
            && second.is_full()
            && let (Some(one), Some(other)) = (first.front_mut(), second.front_mut())
        {
            select(one.finished(), other.finished()).await;
        }
    }
    udp.reserve_ahead(1);
    let [first, second] = sent.map(|sent| Came {
        datagrams: sent,
        octets: u32::try_from(octets)
            .unwrap_or(u32::MAX)
            .saturating_mul(sent),
        next: sent,
    });
    of_two(
        window.ends(timer.now(), (first.datagrams, first.octets, first.next)),
        Some(second),
    )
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

    /// Each has one in its turn, by one port, and the first again behind the last.
    #[test]
    fn so_many_hosts_have_a_datagram_each_by_turns() {
        let all = All {
            first: Ipv4Address::new([10, 234, 0, 254]),
            port: 7,
            hosts: 3,
        };
        let to = [0, 1, 2, 3].map(|number| all.of(number));
        assert!(to.iter().all(|remote| remote.port == 7));
        assert_eq!(
            to.map(|remote| remote.address.octets()),
            [
                [10, 234, 0, 254],
                [10, 234, 0, 255],
                [10, 234, 1, 0],
                [10, 234, 0, 254]
            ]
        );
    }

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
