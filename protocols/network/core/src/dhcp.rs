//! The DHCPv4 client of the one interface; its server is [`server`].
//!
//! SOURCE: RFC 2131, 3.1, 3.2, 4.1 and 4.4 (client behaviour, Figure 5's
//! states, Table 5's fields and options); RFC 2132 for the options. The
//! client's own times: a DISCOVER's first repeat after 250 ms, doubling to
//! 10 s in one transaction; REQUEST retries after 5 s, doubling every two,
//! five in all; renewals and rebinds after half the time left, no less than
//! 60 s apart. Each wait is jittered down by up to a quarter, as RFC 2131, 4.1 asks for a randomized backoff; a lease
//! counts from its REQUEST's first acceptance by the port, RFC 2131, 4.4.1 and
//! 4.4.5; a renewal goes to the server identifier, RFC 2131, 4.1; an ACK
//! without a lease time or subnet mask is refused, not given a default; a link
//! that comes back with a lease runs INIT-REBOOT, RFC 2131, 3.2 and 4.4.2,
//! its REQUEST at once and three times in all on the DISCOVER's schedule.
//! Unanswered, it discovers anew with the address in use: the link may be
//! another network's, whose server has no record of this client and so "MUST
//! remain silent" (4.3.2), or our server is away for a while, and gives the
//! same address as it is back. The address goes with a NAK, with another
//! one's ACK, or at the lease's end (3.7); no repeat extends the lease,
//! whose times count from the REQUEST that won it.
//!
//! No address conflict detection: an offered address is bound without an ARP
//! probe (RFC 2131, 2.2 and 4.4.1; RFC 5227), and no DECLINE is ever sent.

use crate::Mtu;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Length;
use oer_portable_values_wire::{Error, Writer};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dhcp::{
    self, DhcpMessage, Fixed, Flags, HEADER_LEN, HardwareType, MessageSize, MessageType, Op,
    OptionCode, Seconds,
};

pub(crate) mod server;

use oer_protocols_network_wire::ip::IPV4_HEADER_LEN;
use oer_protocols_network_wire::transport::UDP_HEADER_LEN;

use crate::interface::{Ipv4, PrefixLength, is_unicast};
use crate::serial::{Serial, Serials};

/// The first wait for an OFFER: a first DISCOVER can reach an access point
/// before its port opens, which a station cannot see (up to 119 ms after the
/// handshake's last message, seen on the stand).
const DISCOVER_FIRST: Duration = Duration::from_millis(250);
/// The longest wait for an OFFER.
const DISCOVER_MOST: Duration = Duration::from_secs(10);
/// The first wait for an ACK to the REQUEST that answers an OFFER; it doubles
/// every two tries.
const REQUEST_FIRST: Duration = Duration::from_secs(5);
/// REQUESTs to an OFFER before discovery starts again.
const REQUEST_TRIES: u8 = 5;
/// REQUESTs of an INIT-REBOOT before the client discovers anew. They go on the
/// DISCOVER's schedule, from [`DISCOVER_FIRST`] doubling, so that this takes
/// 1.3 to 1.75 s: a rejoin meets the same race as a first join, its first
/// message reaching the access point before the pairwise key and AUTHORIZED,
/// and two are left. RFC 2131, 3.2 (3) leaves the number to the client and
/// has four in 60 s as an example; this one loses nothing by asking sooner,
/// for its address stays in use.
const REBOOT_TRIES: u8 = 3;
/// RFC 2131, 4.4.5: the shortest wait between renewal or rebinding REQUESTs.
const RENEW_LEAST: Duration = Duration::from_secs(60);
/// RFC 2132, 9.8: the subnet mask, router and domain name servers.
const PARAMETERS: [u8; 3] = [
    OptionCode::SUBNET_MASK.value(),
    OptionCode::ROUTER.value(),
    OptionCode::DOMAIN_NAME_SERVER.value(),
];
/// RFC 2132, 9.14 and the ARP hardware type 1: Ethernet.
const HARDWARE_ETHERNET: HardwareType = HardwareType::ETHERNET;
/// The largest IPv4 header, RFC 791, 3.1 (IHL of 15 words), and UDP's.
const HEADERS_MOST: u16 = 60 + 8;
/// The octets of a message of either side, at most what a datagram that every host takes carries
/// behind the least headers.
pub(crate) type MessageLength =
    Length<{ Mtu::EVERY_HOSTS.octets() as usize - IPV4_HEADER_LEN - UDP_HEADER_LEN }>;
/// The domain name servers a lease keeps.
pub const DNS_SERVERS: usize = 3;
/// RFC 2131, 3.3: a lease time of all ones is infinite. The client keeps it for its
/// value in seconds, some 136 years, as any other; a server does not give it.
const INFINITE: u32 = u32::MAX;

/// The client's state, RFC 2131, 4.4, Figure 5, with the lease it holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DhcpState {
    /// INIT and SELECTING: a DISCOVER is owed or waits for an OFFER.
    Selecting,
    /// A REQUEST answers an OFFER.
    Requesting,
    Bound(Lease),
    /// Past T1: REQUESTs go to the server that leased the address.
    Renewing(Lease),
    /// Past T2: REQUESTs go to every server.
    Rebinding(Lease),
    /// INIT-REBOOT and REBOOTING: the link came back, and a REQUEST asks to
    /// keep the lease; the address stays in use meanwhile, RFC 2131, 3.7.
    Rebooting(Lease),
    /// Nobody answered that: a DISCOVER names the address held as the wanted
    /// one, or a REQUEST answers an OFFER, and the address stays in use until
    /// a server says otherwise or the lease ends.
    // RFC 2131, Figure 5 has no such state. 3.2 (3) and 3.7 let the client use
    // its address for the rest of the lease, and nothing forbids to discover
    // meanwhile.
    Reselecting(Lease),
}

impl DhcpState {
    /// The lease held there.
    pub const fn lease(&self) -> Option<&Lease> {
        match self {
            Self::Bound(lease)
            | Self::Renewing(lease)
            | Self::Rebinding(lease)
            | Self::Rebooting(lease)
            | Self::Reselecting(lease) => Some(lease),
            Self::Selecting | Self::Requesting => None,
        }
    }
}

/// The domain name servers of a lease, in the server's order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Servers {
    addresses: [Ipv4Address; DNS_SERVERS],
    count: Length<DNS_SERVERS>,
}

impl Default for Servers {
    fn default() -> Self {
        Self::NONE
    }
}

impl Servers {
    /// Nobody.
    pub const NONE: Self = Self {
        addresses: [Ipv4Address::UNSPECIFIED; DNS_SERVERS],
        count: Length::ZERO,
    };

    /// `addresses`, in their order of preference: at most [`DNS_SERVERS`],
    /// checked at compile time.
    ///
    /// ```compile_fail,E0080
    /// use oer_protocols_network_core::Servers;
    /// use oer_protocols_network_wire::address::Ipv4Address;
    /// let _ = Servers::of([Ipv4Address::new([192, 0, 2, 1]); 4]);
    /// ```
    pub const fn of<const N: usize>(addresses: [Ipv4Address; N]) -> Self {
        let mut all = [Ipv4Address::UNSPECIFIED; DNS_SERVERS];
        let (mut slots, mut given) = (all.as_mut_slice(), addresses.as_slice());
        while let ([slot, rest @ ..], [address, after @ ..]) = (slots, given) {
            *slot = *address;
            (slots, given) = (rest, after);
        }
        Self {
            addresses: all,
            count: Length::constant::<N>(),
        }
    }

    pub fn as_slice(&self) -> &[Ipv4Address] {
        self.count.prefix(&self.addresses)
    }

    fn push(&mut self, address: Ipv4Address) {
        let at = self.count.get();
        if let Ok(count) = Length::new(at.saturating_add(1))
            && let Some(slot) = self.addresses.get_mut(at)
        {
            *slot = address;
            self.count = count;
        }
    }
}

/// A lease, as a server granted it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lease {
    /// The address, its prefix and the router, RFC 2132, 3.3 and 3.5.
    pub ipv4: Ipv4,
    /// RFC 2132, 3.8: the unicast ones, at most [`DNS_SERVERS`].
    pub dns: Servers,
    /// RFC 2132, 9.7: where renewals go.
    pub server: Ipv4Address,
    /// When the REQUEST that won it was first accepted: the times count from
    /// here.
    pub obtained: Instant,
    /// T1, T2 and the end, RFC 2131, 4.4.5.
    pub renew: Instant,
    pub rebind: Instant,
    pub expires: Instant,
}

/// Why a server's message was dropped. The client goes on as it was.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DhcpDrop {
    /// Not a DHCP message, RFC 2131, 2.
    Malformed(dhcp::DhcpError),
    /// 'op' is not BOOTREPLY.
    NotReply,
    /// 'htype' and 'hlen' are not Ethernet's.
    Hardware,
    /// 'chaddr' is another client's.
    Foreign,
    /// The client identifier it returns is another client's, RFC 6842, 3.
    Identifier,
    /// No DHCP Message Type, RFC 2132, 9.6.
    NoType,
    /// 'xid' is not the open transaction's, RFC 2131, 4.4.1 and 4.4.5.
    Transaction,
    /// No server identifier, which RFC 2131, Table 3 makes a server send.
    NoServer,
    /// A message this state does not take, RFC 2131, Figure 5.
    Unexpected,
    /// An OFFER of an address that is no host's, or from no host.
    Offer,
    /// An ACK whose lease cannot be used.
    Lease(LeaseFault),
}

/// What makes an ACK's lease unusable.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeaseFault {
    /// 'yiaddr' is no host's, or its network's own or broadcast address.
    Address,
    /// No subnet mask of four contiguous octets, RFC 2132, 3.3.
    Mask,
    /// No lease time of four octets, RFC 2132, 9.2, or a zero one.
    Time,
    /// A router option not of whole addresses, or a first router off the
    /// network, RFC 2132, 3.5.
    Router,
    /// A domain name server option not of whole addresses, RFC 2132, 3.8.
    Servers,
    /// The lease, counted from its REQUEST, ended before its ACK came:
    /// RFC 2131, 4.4.5 has its address no longer used.
    Expired,
}

/// Where a message goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Destination {
    Broadcast,
    /// The leasing server, through the neighbor table.
    Server(Ipv4Address),
}

/// A message the client owes the port, as values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Outgoing {
    kind: MessageType,
    xid: u32,
    secs: oer_protocols_network_wire::dhcp::ElapsedSeconds,
    ciaddr: Ipv4Address,
    requested: Option<Ipv4Address>,
    server: Option<Ipv4Address>,
    hardware: Eui48,
    largest: MessageSize,
    pub(crate) source: Ipv4Address,
    pub(crate) destination: Ipv4Address,
}

impl Outgoing {
    /// The message's octets.
    pub(crate) const fn length(&self) -> MessageLength {
        /// Message type, client identifier, maximum size, parameters, end.
        const ALWAYS: usize = HEADER_LEN + 3 + 9 + 4 + (2 + PARAMETERS.len()) + 1;
        /// An address option.
        const ADDRESS: usize = 6;
        match (self.requested.is_some(), self.server.is_some()) {
            (false, false) => Length::constant::<ALWAYS>(),
            (true, false) | (false, true) => Length::constant::<{ ALWAYS + ADDRESS }>(),
            (true, true) => Length::constant::<{ ALWAYS + 2 * ADDRESS }>(),
        }
    }

    /// Write it at the front of `writer`, RFC 2131, Table 5.
    pub(crate) fn write(&self, writer: &mut Writer<'_>) -> Result<(), Error> {
        let [h0, h1, h2, h3, h4, h5] = self.hardware.octets();
        Fixed {
            op: Op::Request,
            htype: HARDWARE_ETHERNET,
            hlen: 6,
            hops: 0,
            xid: self.xid,
            secs: self.secs,
            // RFC 2131, 4.1: this client takes unicast before it has an
            // address, so it clears the Ipv4Address::BROADCAST bit.
            flags: Flags::from_bytes([0; 2]),
            ciaddr: self.ciaddr,
            yiaddr: Ipv4Address::UNSPECIFIED,
            siaddr: Ipv4Address::UNSPECIFIED,
            giaddr: Ipv4Address::UNSPECIFIED,
            chaddr: [h0, h1, h2, h3, h4, h5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        }
        .write(writer)?;
        dhcp::write_option(writer, OptionCode::MESSAGE_TYPE, &[self.kind.encoding()])?;
        dhcp::write_option(
            writer,
            OptionCode::CLIENT_IDENTIFIER,
            &identifier(self.hardware),
        )?;
        if let Some(requested) = self.requested {
            dhcp::write_option(writer, OptionCode::REQUESTED_ADDRESS, requested.as_octets())?;
        }
        if let Some(server) = self.server {
            dhcp::write_option(writer, OptionCode::SERVER_IDENTIFIER, server.as_octets())?;
        }
        dhcp::write_option(
            writer,
            OptionCode::MAXIMUM_MESSAGE_SIZE,
            &self.largest.to_bytes(),
        )?;
        dhcp::write_option(writer, OptionCode::PARAMETER_REQUEST_LIST, &PARAMETERS)?;
        dhcp::write_end(writer)
    }
}

/// SplitMix64: the client's transaction identifiers and jitter. Any seed
/// works, zero too.
#[derive(Clone, Copy, Debug)]
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `wait` less up to a quarter of it: the draw's high half scales the
    /// quarter, so no 64-bit division runs.
    fn jitter(&mut self, wait: Duration) -> Duration {
        let quarter = wait.divided::<4>().record_micros();
        let draw = u32::try_from(self.next() >> 32).unwrap_or(0);
        let less = u64::from(draw).saturating_mul(u64::from(quarter)) >> 32;
        wait.saturating_sub(Duration::from_micros(less))
    }
}

/// What a phase that sends waits for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Turn {
    /// Its message is owed; a grant names it by this serial.
    Owed(Serial),
    /// Its message is owed again at this time.
    At(Instant),
}

/// Whether the port took a REQUEST of this transaction.
#[derive(Clone, Copy, Debug)]
enum Taken {
    NotYet,
    /// The first one then: the lease of its ACK counts from here.
    Since(Instant),
}

impl Taken {
    /// The port took a REQUEST at `now`.
    const fn note(&mut self, now: Instant) {
        if let Self::NotYet = *self {
            *self = Self::Since(now);
        }
    }
}

/// Where the client stands, RFC 2131, Figure 5, with what exists there.
#[derive(Clone, Copy, Debug)]
enum Phase {
    /// No link was up yet.
    Init,
    Selecting {
        turn: Turn,
        wait: Duration,
        /// The lease in use, of a client that nobody let keep it.
        held: Option<Lease>,
    },
    Requesting {
        turn: Turn,
        taken: Taken,
        tries: u8,
        server: Ipv4Address,
        offered: Ipv4Address,
        /// As there.
        held: Option<Lease>,
    },
    Bound(Lease),
    Renewing {
        turn: Turn,
        taken: Taken,
        lease: Lease,
    },
    Rebinding {
        turn: Turn,
        taken: Taken,
        lease: Lease,
    },
    Rebooting {
        turn: Turn,
        taken: Taken,
        wait: Duration,
        tries: u8,
        lease: Lease,
    },
}

impl Phase {
    const fn lease(&self) -> Option<&Lease> {
        match self {
            Self::Bound(lease)
            | Self::Renewing { lease, .. }
            | Self::Rebinding { lease, .. }
            | Self::Rebooting { lease, .. } => Some(lease),
            Self::Selecting { held, .. } | Self::Requesting { held, .. } => held.as_ref(),
            Self::Init => None,
        }
    }

    const fn turn(&self) -> Option<Turn> {
        match self {
            Self::Selecting { turn, .. }
            | Self::Requesting { turn, .. }
            | Self::Renewing { turn, .. }
            | Self::Rebinding { turn, .. }
            | Self::Rebooting { turn, .. } => Some(*turn),
            Self::Init | Self::Bound(_) => None,
        }
    }
}

/// The link, as the client last heard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Link {
    Down,
    /// Up, at this epoch.
    Up(u64),
}

/// What a look at the time did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// One transition.
    Taken,
    /// None: no time came.
    Nothing,
}

/// The client.
#[derive(Debug)]
pub(crate) struct Client {
    hardware: Eui48,
    /// The longest message it takes, told to the server.
    largest: MessageSize,
    random: Random,
    phase: Phase,
    xid: u32,
    /// When this acquisition or renewal began, for 'secs'.
    began: Instant,
    link: Link,
}

/// The identifier this client sends: its hardware type and address,
/// RFC 2132, 9.14.
const fn identifier(hardware: Eui48) -> [u8; 7] {
    let [h0, h1, h2, h3, h4, h5] = hardware.octets();
    [HARDWARE_ETHERNET.value(), h0, h1, h2, h3, h4, h5]
}

/// `wait` doubled, to [`DISCOVER_MOST`].
fn doubled(wait: Duration) -> Duration {
    wait.saturating_mul(2).lesser(DISCOVER_MOST)
}

/// The next message's serial.
const fn owe(serial: &mut Serials) -> Turn {
    Turn::Owed(serial.next())
}

impl Client {
    pub(crate) fn new(hardware: Eui48, mtu: Mtu, seed: u64) -> Self {
        let mut random = Random(seed);
        let xid = xid(&mut random);
        Self {
            hardware,
            // RFC 2132, 9.10: what one IPv4 datagram of the MTU carries
            // with the largest headers, and no less than 576.
            largest: MessageSize::from_bytes([0; 2]).with_octets(
                mtu.octets()
                    .saturating_sub(HEADERS_MOST)
                    .max(Mtu::EVERY_HOSTS.octets()),
            ),
            random,
            phase: Phase::Init,
            xid,
            began: Instant::from_micros(0),
            link: Link::Down,
        }
    }

    /// INIT, with no lease and no link: the next one up asks anew, by another transaction.
    pub(crate) const fn begins(&mut self) {
        self.phase = Phase::Init;
        self.link = Link::Down;
    }

    pub(crate) const fn lease(&self) -> Option<&Lease> {
        self.phase.lease()
    }

    /// Whether the lease the address stands on is over at `now`, though no
    /// tick has taken it away yet.
    pub(crate) fn expired(&self, now: Instant) -> bool {
        self.lease().is_some_and(|lease| now >= lease.expires)
    }

    pub(crate) const fn state(&self) -> DhcpState {
        match self.phase {
            Phase::Selecting {
                held: Some(lease), ..
            }
            | Phase::Requesting {
                held: Some(lease), ..
            } => DhcpState::Reselecting(lease),
            Phase::Init | Phase::Selecting { held: None, .. } => DhcpState::Selecting,
            Phase::Requesting { held: None, .. } => DhcpState::Requesting,
            Phase::Bound(lease) => DhcpState::Bound(lease),
            Phase::Renewing { lease, .. } => DhcpState::Renewing(lease),
            Phase::Rebinding { lease, .. } => DhcpState::Rebinding(lease),
            Phase::Rebooting { lease, .. } => DhcpState::Rebooting(lease),
        }
    }

    fn new_transaction(&mut self, now: Instant) {
        self.xid = xid(&mut self.random);
        self.began = now;
    }

    /// INIT: a new transaction, its DISCOVER owed now, the lease `held` in use meanwhile.
    fn restart(&mut self, now: Instant, held: Option<Lease>, serial: &mut Serials) {
        self.new_transaction(now);
        self.phase = Phase::Selecting {
            turn: owe(serial),
            wait: DISCOVER_FIRST,
            held,
        };
    }

    /// The link is up, at `epoch`. A new link is a new network as far as
    /// this client knows, RFC 2131, 3.7: with a lease it asks to keep it
    /// (INIT-REBOOT, 4.4.2), and without one it starts discovery over at once,
    /// even mid-backoff: a message spent on the old link never reached this
    /// one.
    pub(crate) fn link_up(&mut self, now: Instant, epoch: u64, serial: &mut Serials) {
        if self.link == Link::Up(epoch) {
            return;
        }
        self.link = Link::Up(epoch);
        if let Some(lease) = self.phase.lease().copied() {
            self.new_transaction(now);
            self.phase = Phase::Rebooting {
                turn: owe(serial),
                taken: Taken::NotYet,
                wait: DISCOVER_FIRST,
                tries: 0,
                lease,
            };
        } else {
            self.restart(now, None, serial);
        }
    }

    /// The link is down: nothing is sent until it is up; the lease's times
    /// go on.
    pub(crate) const fn link_down(&mut self) {
        self.link = Link::Down;
    }

    /// Advance to `now`: expire the lease, enter RENEWING or REBINDING, and
    /// owe what a retransmission time asks for.
    pub(crate) fn tick(&mut self, now: Instant, serial: &mut Serials) {
        // Each pass moves the phase forward or stops: Rebooting → Bound →
        // Renewing → Rebinding at most.
        for _ in 0..4 {
            if self.expired(now) {
                // RFC 2131, 4.4.5: the client MUST stop using the address.
                self.restart(now, None, serial);
            }
            if self.step(now, serial) == Step::Nothing {
                break;
            }
        }
    }

    /// One transition `now` asks for.
    fn step(&mut self, now: Instant, serial: &mut Serials) -> Step {
        let due = |turn: Turn| matches!(turn, Turn::At(at) if now >= at);
        match &mut self.phase {
            // A repeat keeps its transaction: a slow OFFER answers it as
            // well as the last DISCOVER.
            Phase::Selecting { turn, .. } if due(*turn) => *turn = owe(serial),
            Phase::Requesting {
                turn, tries, held, ..
            } if due(*turn) => {
                if *tries >= REQUEST_TRIES {
                    let held = *held;
                    self.restart(now, held, serial);
                } else {
                    *turn = owe(serial);
                }
            }
            Phase::Rebooting {
                turn, tries, lease, ..
            } if due(*turn) => {
                if *tries >= REBOOT_TRIES {
                    let held = Some(*lease);
                    self.restart(now, held, serial);
                } else {
                    *turn = owe(serial);
                }
            }
            Phase::Bound(lease) | Phase::Renewing { lease, .. } if now >= lease.rebind => {
                let lease = *lease;
                self.new_transaction(now);
                self.phase = Phase::Rebinding {
                    turn: owe(serial),
                    taken: Taken::NotYet,
                    lease,
                };
            }
            Phase::Bound(lease) if now >= lease.renew => {
                let lease = *lease;
                self.new_transaction(now);
                self.phase = Phase::Renewing {
                    turn: owe(serial),
                    taken: Taken::NotYet,
                    lease,
                };
            }
            Phase::Renewing { turn, taken, .. } | Phase::Rebinding { turn, taken, .. }
                if due(*turn) =>
            {
                *taken = Taken::NotYet;
                *turn = owe(serial);
                self.xid = xid(&mut self.random);
            }
            _ => return Step::Nothing,
        }
        Step::Taken
    }

    /// When [`Self::tick`] has work.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        let next = match self.phase.turn() {
            Some(Turn::At(at)) => Some(at),
            Some(Turn::Owed(_)) | None => None,
        };
        let lease = match &self.phase {
            Phase::Bound(lease) => Some(lease.renew.min(lease.expires)),
            Phase::Renewing { lease, .. } => Some(lease.rebind.min(lease.expires)),
            Phase::Rebinding { lease, .. } | Phase::Rebooting { lease, .. } => Some(lease.expires),
            Phase::Selecting { held, .. } | Phase::Requesting { held, .. } => {
                held.as_ref().map(|lease| lease.expires)
            }
            Phase::Init => None,
        };
        [next, lease].into_iter().flatten().min()
    }

    /// The serial of the message owed, while the link is up to carry it.
    pub(crate) const fn owed(&self) -> Option<Serial> {
        match (self.link, self.phase.turn()) {
            (Link::Up(_), Some(Turn::Owed(serial))) => Some(serial),
            _ => None,
        }
    }

    /// Where the owed message goes.
    pub(crate) const fn destination(&self) -> Destination {
        match self.phase {
            Phase::Renewing { lease, .. } => Destination::Server(lease.server),
            _ => Destination::Broadcast,
        }
    }

    /// The message of `serial`, while it is owed, RFC 2131, Table 5.
    pub(crate) fn message(&self, now: Instant, serial: Serial) -> Option<Outgoing> {
        if self.owed() != Some(serial) {
            return None;
        }
        let (kind, ciaddr, requested, server) = match &self.phase {
            // RFC 2131, 4.4.1: the client "MAY suggest a network address".
            Phase::Selecting { held, .. } => {
                let wanted = held.as_ref().map(|lease| lease.ipv4.address());
                (MessageType::Discover, None, wanted, None)
            }
            Phase::Requesting {
                server, offered, ..
            } => (MessageType::Request, None, Some(*offered), Some(*server)),
            Phase::Renewing { lease, .. } | Phase::Rebinding { lease, .. } => {
                (MessageType::Request, Some(lease.ipv4.address()), None, None)
            }
            // RFC 2131, 3.2 (1): 'ciaddr' MUST NOT be filled in.
            Phase::Rebooting { lease, .. } => {
                (MessageType::Request, None, Some(lease.ipv4.address()), None)
            }
            Phase::Init | Phase::Bound(_) => return None,
        };
        let secs = oer_protocols_network_wire::dhcp::ElapsedSeconds::new(
            u16::try_from(now.saturating_duration_since(self.began).whole_secs())
                .unwrap_or(u16::MAX),
        );
        let destination = match self.destination() {
            Destination::Broadcast => Ipv4Address::BROADCAST,
            Destination::Server(server) => server,
        };
        Some(Outgoing {
            kind,
            xid: self.xid,
            secs,
            ciaddr: ciaddr.unwrap_or(Ipv4Address::UNSPECIFIED),
            requested,
            server,
            hardware: self.hardware,
            largest: self.largest,
            // RFC 2131, 4.1: before it has its address, a client sends
            // from 0.
            source: ciaddr.unwrap_or(Ipv4Address::UNSPECIFIED),
            destination,
        })
    }

    /// The port took the message of `serial`: its retransmission time starts
    /// now, the attempt counts toward its phase's backoff and tries, and a
    /// REQUEST's lease counts from the first one the port took.
    pub(crate) fn sent(&mut self, now: Instant, serial: Serial) {
        if !self.owes(serial) {
            return;
        }
        self.end_attempt(now);
        match &mut self.phase {
            Phase::Selecting { wait, .. } => *wait = doubled(*wait),
            Phase::Rebooting {
                wait, taken, tries, ..
            } => {
                *wait = doubled(*wait);
                *tries = tries.saturating_add(1);
                taken.note(now);
            }
            Phase::Requesting { tries, taken, .. } => {
                *tries = tries.saturating_add(1);
                taken.note(now);
            }
            Phase::Renewing { taken, .. } | Phase::Rebinding { taken, .. } => taken.note(now),
            Phase::Init | Phase::Bound(_) => {}
        }
    }

    /// The message of `serial` was refused for good, by the port or for a
    /// neighbor that never answered: nothing went, so neither a try nor the
    /// lease's start counts, and the backoff stays where it is. The next
    /// attempt still waits for its phase's time, so a refusal neither spins
    /// nor loses the client's wake. A `serial` no longer owed changes nothing.
    pub(crate) fn refused(&mut self, now: Instant, serial: Serial) {
        if self.owes(serial) {
            self.end_attempt(now);
        }
    }

    /// Whether the message of `serial` is owed, the link up or not.
    fn owes(&self, serial: Serial) -> bool {
        self.phase.turn() == Some(Turn::Owed(serial))
    }

    /// End the present attempt: the next one comes at the phase's present
    /// wait.
    fn end_attempt(&mut self, now: Instant) {
        let random = &mut self.random;
        let (turn, wait) = match &mut self.phase {
            Phase::Init | Phase::Bound(_) => return,
            Phase::Selecting { turn, wait, .. } | Phase::Rebooting { turn, wait, .. } => {
                (turn, random.jitter(*wait))
            }
            Phase::Requesting { turn, tries, .. } => {
                let doublings = 1_u64.checked_shl(u32::from(*tries / 2)).unwrap_or(u64::MAX);
                (turn, random.jitter(REQUEST_FIRST.saturating_mul(doublings)))
            }
            // RFC 2131, 4.4.5: half the time left to T2, or to the end, no
            // less than 60 s; a renewal never waits past T2.
            Phase::Renewing { turn, lease, .. } => {
                let left = lease.rebind.saturating_duration_since(now);
                (turn, half(left).max(RENEW_LEAST).min(left))
            }
            Phase::Rebinding { turn, lease, .. } => {
                let left = lease.expires.saturating_duration_since(now);
                (turn, half(left).max(RENEW_LEAST))
            }
        };
        *turn = Turn::At(now.saturating_add(wait));
    }

    /// A server's message from IPv4 `source`, RFC 2131, 4.4.
    ///
    /// # Errors
    /// [`DhcpDrop`]: the client goes on as it was.
    pub(crate) fn input(
        &mut self,
        now: Instant,
        source: Ipv4Address,
        bytes: &[u8],
        serial: &mut Serials,
    ) -> Result<(), DhcpDrop> {
        let message = DhcpMessage::parse(bytes).map_err(DhcpDrop::Malformed)?;
        let fixed = message.fixed;
        if fixed.op != Op::Reply {
            return Err(DhcpDrop::NotReply);
        }
        if fixed.htype != HARDWARE_ETHERNET || fixed.hlen != 6 {
            return Err(DhcpDrop::Hardware);
        }
        if fixed.chaddr.get(..6) != Some(self.hardware.as_octets().as_slice()) {
            return Err(DhcpDrop::Foreign);
        }
        // RFC 6842, 3: a server returns the identifier it was sent, and a
        // client compares it; one that follows RFC 2131 alone returns none.
        if message
            .option(OptionCode::CLIENT_IDENTIFIER)
            .is_some_and(|returned| returned != identifier(self.hardware))
        {
            return Err(DhcpDrop::Identifier);
        }
        let kind = message.message_type().ok_or(DhcpDrop::NoType)?;
        if fixed.xid != self.xid {
            return Err(DhcpDrop::Transaction);
        }
        let server =
            address_of(message.option(OptionCode::SERVER_IDENTIFIER)).ok_or(DhcpDrop::NoServer)?;
        match (self.phase, kind) {
            (Phase::Init | Phase::Selecting { .. }, MessageType::Offer) => {
                // The first OFFER is taken, RFC 2131, 4.4.1.
                if !is_unicast(fixed.yiaddr) || !is_unicast(source) {
                    return Err(DhcpDrop::Offer);
                }
                self.phase = Phase::Requesting {
                    turn: owe(serial),
                    taken: Taken::NotYet,
                    tries: 0,
                    server,
                    offered: fixed.yiaddr,
                    held: self.phase.lease().copied(),
                };
                Ok(())
            }
            (
                Phase::Requesting { taken, .. }
                | Phase::Renewing { taken, .. }
                | Phase::Rebinding { taken, .. }
                | Phase::Rebooting { taken, .. },
                MessageType::Ack,
            ) => {
                let obtained = match taken {
                    Taken::Since(first) => first,
                    Taken::NotYet => now,
                };
                let lease = lease(&message, server, obtained).map_err(DhcpDrop::Lease)?;
                // RFC 2131, 4.4.5: a lease counts from its REQUEST, and one
                // already over grants no use; the client goes on as it was.
                if now >= lease.expires {
                    return Err(DhcpDrop::Lease(LeaseFault::Expired));
                }
                self.phase = Phase::Bound(lease);
                Ok(())
            }
            (
                Phase::Requesting { .. }
                | Phase::Renewing { .. }
                | Phase::Rebinding { .. }
                | Phase::Rebooting { .. },
                MessageType::Nak,
            ) => {
                // RFC 2131, Figure 5 and 3.2 (3): back to INIT, and no address
                // is used any more.
                self.restart(now, None, serial);
                Ok(())
            }
            _ => Err(DhcpDrop::Unexpected),
        }
    }
}

/// The lease an ACK grants, counted from `obtained`.
fn lease(
    message: &DhcpMessage<'_>,
    server: Ipv4Address,
    obtained: Instant,
) -> Result<Lease, LeaseFault> {
    let address = message.fixed.yiaddr;
    if !is_unicast(address) {
        return Err(LeaseFault::Address);
    }
    let mask = address_of(message.option(OptionCode::SUBNET_MASK)).ok_or(LeaseFault::Mask)?;
    let ones = mask.bits().leading_ones();
    let prefix = usize::try_from(ones)
        .ok()
        .and_then(|ones| PrefixLength::new(ones).ok())
        .ok_or(LeaseFault::Mask)?;
    if mask.bits().checked_shl(ones).unwrap_or(0) != 0 {
        return Err(LeaseFault::Mask);
    }
    // The first router that is a host, in the server's order of preference,
    // RFC 2132, 3.5: one of 0.0.0.0 is none.
    let router = match message.option(OptionCode::ROUTER) {
        None => None,
        Some(routers) => {
            let mut first = None;
            let mut rest = routers;
            while !rest.is_empty() {
                let (router, after) = rest
                    .split_first_chunk::<{ Ipv4Address::LEN }>()
                    .ok_or(LeaseFault::Router)?;
                first =
                    first.or(Some(Ipv4Address::new(*router)).filter(|router| is_unicast(*router)));
                rest = after;
            }
            if routers.is_empty() {
                return Err(LeaseFault::Router);
            }
            first
        }
    };
    let ipv4 = Ipv4::new(address, prefix, router).map_err(|_| LeaseFault::Router)?;
    if ipv4.is_network(address) || ipv4.is_directed_broadcast(address) {
        return Err(LeaseFault::Address);
    }
    let mut dns = Servers::default();
    if let Some(servers) = message.option(OptionCode::DOMAIN_NAME_SERVER) {
        if servers.is_empty() {
            return Err(LeaseFault::Servers);
        }
        let mut rest = servers;
        while !rest.is_empty() {
            let (server, after) = rest
                .split_first_chunk::<{ Ipv4Address::LEN }>()
                .ok_or(LeaseFault::Servers)?;
            let server = Ipv4Address::new(*server);
            // Some servers name 0.0.0.0 for an empty slot: only hosts are
            // kept.
            if is_unicast(server) {
                dns.push(server);
            }
            rest = after;
        }
    }
    let seconds = |code| {
        message
            .option(code)
            .and_then(|data| data.first_chunk::<4>().filter(|_| data.len() == 4))
            .map(|data| Seconds::from_bytes(*data).value())
    };
    let length = seconds(OptionCode::LEASE_TIME)
        .filter(|seconds| *seconds != 0)
        .ok_or(LeaseFault::Time)?;
    let length = Duration::from_secs(length);
    let (renew, rebind) = times(
        length,
        seconds(OptionCode::RENEWAL_TIME).map(Duration::from_secs),
        seconds(OptionCode::REBINDING_TIME).map(Duration::from_secs),
    );
    Ok(Lease {
        ipv4,
        dns,
        server,
        obtained,
        renew: obtained.saturating_add(renew),
        rebind: obtained.saturating_add(rebind),
        expires: obtained.saturating_add(length),
    })
}

/// T1 and T2 of a lease of `length`, always T1 < T2 < the lease, as RFC 2131,
/// 4.4.5 requires: the server's when they are so ordered; with T1 alone below
/// the lease, T2 three quarters of the way from it to the end; with T2 alone above zero and below the lease, T1 half the lease,
/// or half T2 when T2 comes first; otherwise, values out of that order
/// included, the defaults, half and seven eighths. A lease is at least one
/// second, so each of these is strict.
fn times(length: Duration, t1: Option<Duration>, t2: Option<Duration>) -> (Duration, Duration) {
    let half_lease = half(length);
    match (t1, t2) {
        (Some(t1), Some(t2)) if t1 < t2 && t2 < length => (t1, t2),
        (Some(t1), None) if t1 < length => {
            let gap = length.saturating_sub(t1);
            (t1, t1.saturating_add(gap.divided::<4>().saturating_mul(3)))
        }
        (None, Some(t2)) if !t2.is_zero() && t2 < length => {
            let t1 = if half_lease < t2 {
                half_lease
            } else {
                half(t2)
            };
            (t1, t2)
        }
        _ => (half_lease, length.divided::<8>().saturating_mul(7)),
    }
}

/// A transaction identifier: the high half of the next draw.
fn xid(random: &mut Random) -> u32 {
    u32::try_from(random.next() >> 32).unwrap_or(0)
}

const fn half(duration: Duration) -> Duration {
    duration.divided::<2>()
}

/// One IPv4 address, an option of exactly four octets.
fn address_of(data: Option<&[u8]>) -> Option<Ipv4Address> {
    match data? {
        [a, b, c, d] => Some(Ipv4Address::new([*a, *b, *c, *d])),
        _ => None,
    }
}
