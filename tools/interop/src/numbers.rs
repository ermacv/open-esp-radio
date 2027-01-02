//! Numbered datagrams between the two sides, to one and to everybody: a key that one side has and the other has not loses some,
//! and a number that is missing says so.

use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::num::NonZeroU16;
use std::rc::Rc;

use core::task::Context;

use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::Signal;
use oer_protocols_ieee80211_core_datapath::engine::Peer;
use oer_protocols_ieee80211_core_datapath::lent::LentData;
use oer_protocols_ieee80211_core_datapath::network::{
    Answer, First, Gives, GivesPlaces, Grant, GrantWay, LendsUnit, More, OnItsOwnHart, Receives,
    Room, Sends, TakesGrant, TakesNone,
};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet};
use oer_protocols_ieee80211_runtime::data::{NetworkReady, NetworkWake};
use oer_protocols_ieee80211_testing_model::{ModelLent, ModelRoom};
use oer_protocols_ieee80211_testing_radios::engine::{Behind, MSDU};
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use serde::{Deserialize, Serialize};

/// Of the kernel's side, ours, and everybody.
pub const THEIRS: Ipv4Addr = Ipv4Addr::new(10, 77, 0, 1);
pub const OURS: Ipv4Addr = Ipv4Addr::new(10, 77, 0, 2);
const EVERYBODY: Ipv4Addr = Ipv4Addr::new(10, 77, 0, 255);
const PORT: u16 = 7_700;
/// How often each side sends, to each of the two.
const EACH: Duration = Duration::from_millis(50);

/// To whom a series goes.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum To {
    One,
    Everybody,
}

/// What a datagram has: to whom its series goes, and its number.
const TEXT: usize = 5;

fn text(to: To, number: u32) -> [u8; TEXT] {
    let [a, b, c, d] = number.to_be_bytes();
    [u8::from(to == To::Everybody), a, b, c, d]
}

fn read(text: &[u8]) -> Option<(To, u32)> {
    let (to, number) = text.split_first()?;
    let to = match to {
        0 => To::One,
        1 => To::Everybody,
        _ => return None,
    };
    Some((to, u32::from_be_bytes(*number.first_chunk()?)))
}

/// A series as its receiver has it.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Series {
    came: BTreeSet<u32>,
    /// How many came again.
    pub again: u32,
}

impl Series {
    fn takes(&mut self, number: u32) {
        if !self.came.insert(number) {
            self.again = self.again.saturating_add(1);
        }
    }

    pub fn count(&self) -> usize {
        self.came.len()
    }

    /// The last number that came.
    pub fn last(&self) -> Option<u32> {
        self.came.last().copied()
    }

    /// Those between the first and the last that did not come.
    pub fn missing(&self) -> Vec<u32> {
        let (Some(first), Some(last)) = (self.came.first(), self.came.last()) else {
            return Vec::new();
        };
        (*first..*last)
            .filter(|number| !self.came.contains(number))
            .collect()
    }
}

/// The two series of one way.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Way {
    pub to_one: Series,
    pub to_everybody: Series,
}

impl Way {
    fn takes(&mut self, (to, number): (To, u32)) {
        match to {
            To::One => self.to_one.takes(number),
            To::Everybody => self.to_everybody.takes(number),
        }
    }
}

/// The kernel's side: a socket.
pub struct Kernels {
    socket: UdpSocket,
    next: u32,
    pub came: Way,
}

impl Kernels {
    pub fn new() -> std::io::Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
        socket.set_broadcast(true)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            next: 0,
            came: Way::default(),
        })
    }

    /// Send the next to one and to everybody. Without a link the kernel refuses them, and that is no fault.
    pub fn says(&mut self) {
        for (to, address) in [(To::One, OURS), (To::Everybody, EVERYBODY)] {
            let _refused = self.socket.send_to(&text(to, self.next), (address, PORT));
        }
        self.next = self.next.wrapping_add(1);
    }

    /// Take what came.
    pub fn hears(&mut self) {
        let mut octets = [0; 64];
        while let Ok((length, from)) = self.socket.recv_from(&mut octets) {
            let ours = from == SocketAddrV4::new(OURS, PORT).into();
            if let Some(read) = octets.get(..length).and_then(read).filter(|_| ours) {
                self.came.takes(read);
            }
        }
    }
}

/// The sum of the words of an IPv4 header (RFC 1071), folded.
fn sum_of(header: &[u8]) -> u16 {
    let (words, _) = header.as_chunks::<2>();
    words.iter().fold(0_u16, |sum, word| {
        let (sum, carries) = sum.overflowing_add(u16::from_be_bytes(*word));
        sum.wrapping_add(u16::from(carries))
    })
}

/// The octets of Ethernet's header and of IPv4's.
const ETHERNET: usize = 14;
const IPV4: usize = 20;

/// An Ethernet frame from `from` to `to` with a datagram of ours.
fn datagram((from, to): (Eui48, Eui48), series: To, number: u32) -> Vec<u8> {
    /// Of the datagram with its header, and of the packet.
    const UDP: u8 = 13;
    const WHOLE: u8 = 33;
    const {
        if UDP as usize != 8 + TEXT || WHOLE as usize != UDP as usize + IPV4 {
            panic!("the lengths are those of a text");
        }
    }
    let address = match series {
        To::One => THEIRS,
        To::Everybody => EVERYBODY,
    };
    let header = |check: u16| {
        let [high, low] = check.to_be_bytes();
        let mut header = vec![0x45, 0, 0, WHOLE, 0, 0, 0x40, 0, 64, 17, high, low];
        header.extend(OURS.octets());
        header.extend(address.octets());
        header
    };
    let ip = header(!sum_of(&header(0)));
    let mut frame = [&to.octets()[..], &from.octets(), &[8, 0], &ip].concat();
    frame.extend(PORT.to_be_bytes());
    frame.extend(PORT.to_be_bytes());
    // Without a checksum, which a datagram over IPv4 may say.
    frame.extend([0, UDP, 0, 0]);
    frame.extend(text(series, number));
    frame
}

/// The text of the IPv4 packet `packet`, where it is a datagram to our port.
fn text_of(packet: &[u8]) -> Option<(To, u32)> {
    let port = PORT.to_be_bytes();
    let udp = packet.get(IPV4..).filter(|_| packet.get(9) == Some(&17))?;
    if udp.get(2..4) != Some(&port) {
        return None;
    }
    read(udp.get(8..)?)
}

/// A link that the engine told of, and what is to go to it.
struct Linked<const PEERS: usize> {
    peer: Peer<PEERS>,
    station: Eui48,
    waits: VecDeque<Vec<u8>>,
}

/// The network behind our engine.
pub struct Ours<const PEERS: usize> {
    own: Eui48,
    now: Instant,
    next: Instant,
    number: u32,
    links: Vec<Linked<PEERS>>,
    lent: VecDeque<Grant<ModelRoom, PEERS, MSDU>>,
    stopped: Signal,
    /// The engine is to ask what there is for these.
    raises: Vec<Peer<PEERS>>,
    came: Rc<RefCell<Way>>,
}

impl<const PEERS: usize> Ours<PEERS> {
    /// That of the radio at `own`, which writes what comes into `came`.
    pub fn new(own: [u8; 6], came: Rc<RefCell<Way>>) -> Self {
        Self {
            own: Eui48::new(own),
            now: Instant::EPOCH,
            next: Instant::EPOCH,
            number: 0,
            links: Vec::new(),
            lent: VecDeque::new(),
            stopped: Signal::Quiet,
            raises: Vec::new(),
            came,
        }
    }

    /// Write the next datagrams, when it is their time. To an access point goes what is for everybody too.
    fn writes(&mut self) {
        if self.next > self.now || self.links.is_empty() {
            return;
        }
        self.next = self.now.saturating_add(EACH);
        let group = self
            .links
            .iter()
            .any(|link| link.station == Eui48::BROADCAST);
        let only_the_group = group && self.links.len() == 1;
        // Nobody would hear it, and each that goes to nobody is a number that is missing.
        if only_the_group {
            return;
        }
        for link in &mut self.links {
            let everybody = link.station == Eui48::BROADCAST;
            let series: &[To] = match (everybody, group) {
                (true, _) => &[To::Everybody],
                (false, true) => &[To::One],
                (false, false) => &[To::One, To::Everybody],
            };
            for series in series {
                let to = match series {
                    To::One => link.station,
                    To::Everybody => Eui48::BROADCAST,
                };
                link.waits
                    .push_back(datagram((self.own, to), *series, self.number));
            }
            self.raises.push(link.peer);
        }
        self.number = self.number.wrapping_add(1);
    }
}

impl<const PEERS: usize> Behind<PEERS> for Ours<PEERS> {
    fn is_now(&mut self, now: Instant) {
        self.now = now;
        self.writes();
    }
    fn deadline(&self) -> Option<Instant> {
        (!self.links.is_empty()).then_some(self.next)
    }
    fn stops(&mut self) {
        self.stopped = Signal::Raised;
    }
    fn stopped(&mut self) -> Signal {
        core::mem::take(&mut self.stopped)
    }
    /// It answers each buffer in the pass behind the one that lent it, and keeps no unit.
    fn binding_ends(&mut self) {}
}

impl<const PEERS: usize> Receives<ModelLent, PEERS> for Ours<PEERS> {
    fn round_begins(&mut self) {}
    type Cell<'n>
        = &'n mut Self
    where
        Self: 'n;
    type Places<'n>
        = TakesNone
    where
        Self: 'n;

    fn room(&self, _: Peer<PEERS>) -> Room {
        Room::Some
    }
    fn give(&mut self, _: Peer<PEERS>, _: First, _: NonZeroU16) -> Gives<&mut Self, TakesNone> {
        Gives::Cell(self)
    }
    fn places(&mut self, _: Peer<PEERS>, _: NonZeroU16) -> GivesPlaces<TakesNone> {
        GivesPlaces::NoneYet
    }
}

impl<const PEERS: usize> LendsUnit<ModelLent, PEERS> for &mut Ours<PEERS> {
    fn lend(self, data: LentData<ModelLent, PEERS>) {
        for msdu in data.msdus() {
            if let Some(read) = text_of(msdu.payload) {
                self.came.borrow_mut().takes(read);
            }
        }
    }
}

impl<const PEERS: usize> Sends<ModelRoom, PEERS, MSDU> for Ours<PEERS> {
    const BUFFERS: usize = usize::MAX;
    type Stands = OnItsOwnHart;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, _: Duration) {
        self.links.push(Linked {
            peer,
            station,
            waits: VecDeque::new(),
        });
    }
    fn left(&mut self, peer: Peer<PEERS>) {
        self.links.retain(|link| link.peer != peer);
        self.raises.retain(|raised| *raised != peer);
    }
    fn raised(&mut self, into: &mut QueueSet<PEERS>) {
        for peer in self.raises.drain(..) {
            into.insert(QueueId::new(peer, WmmUserPriority::UP0));
        }
    }
    type Way<'n>
        = &'n mut Self
    where
        Self: 'n;

    fn way(&mut self, _: Peer<PEERS>) -> GrantWay<Self::Way<'_>> {
        GrantWay::Free(self)
    }
    fn answer(&mut self) -> Option<Answer<ModelRoom, PEERS, MSDU>> {
        let mut grant = self.lent.pop_front()?;
        let peer = grant.peer();
        let link = self.links.iter_mut().find(|link| link.peer == peer);
        let Some((frame, left)) =
            link.and_then(|link| Some((link.waits.pop_front()?, link.waits.len())))
        else {
            return Some(grant.unused());
        };
        for (place, octet) in grant.frame().iter_mut().zip(&frame) {
            *place = *octet;
        }
        let payload = Length::clamped(frame.len().saturating_sub(ETHERNET));
        let more = More::of(u8::try_from(left).unwrap_or(u8::MAX));
        Some(grant.written(payload, more))
    }
}

impl<const PEERS: usize> TakesGrant<ModelRoom, PEERS, MSDU> for &mut Ours<PEERS> {
    fn grant(self, grant: Grant<ModelRoom, PEERS, MSDU>) {
        self.lent.push_back(grant);
    }
}

impl<const PEERS: usize> NetworkWake for Ours<PEERS> {
    fn poll_ready(&mut self, _: &mut Context<'_>) -> NetworkReady {
        let sends = if self.raises.is_empty() && self.lent.is_empty() {
            Signal::Quiet
        } else {
            Signal::Raised
        };
        NetworkReady {
            sends,
            ..NetworkReady::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is written is read, and the header's sum is right: with the sum in its place it comes to all ones.
    #[test]
    fn a_datagram_is_read_as_it_was_written() {
        let [one, two] = [1, 2].map(|last| Eui48::new([2, 0, 0, 0, 0, last]));
        for (to, number) in [(To::One, 7), (To::Everybody, 70_000)] {
            let frame = datagram((one, two), to, number);
            assert_eq!(text_of(&frame[14..]), Some((to, number)));
            assert_eq!(sum_of(&frame[ETHERNET..][..IPV4]), 0xffff);
        }
    }

    /// Only what lies between the first and the last is missing.
    #[test]
    fn a_gap_is_what_is_missing() {
        let mut series = Series::default();
        for number in [5, 6, 9, 9] {
            series.takes(number);
        }
        assert_eq!((series.missing(), series.again), (vec![7, 8], 1));
        assert!(Series::default().missing().is_empty());
    }
}
