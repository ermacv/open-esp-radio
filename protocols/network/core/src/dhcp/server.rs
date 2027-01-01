//! The DHCPv4 server of an interface whose address its owner gives.
//!
//! SOURCE: RFC 2131, 4.1 (where a reply goes), 4.2 (who a client is) and 4.3
//! (server behaviour, Table 3's fields and options, Table 4's requests);
//! RFC 2132 for the options; RFC 6842, 3 for the client identifier a reply
//! returns.
//!
//! A place of the table is one address, so two clients never hold one. Its
//! state says until when it holds, and every message reads it at its own
//! time: only a probe's wait has a timer. A lease is bound when its REQUEST is read,
//! so a lost ACK costs a repeated REQUEST, which is answered alike.
//!
//! An address new to its client is asked for on the link before it is offered
//! (RFC 2131, 2.2 and 3.1 (2), a SHOULD; [`Probe`]). Its place is held as an
//! offer's from the DISCOVER on, and the OFFER follows the probe's end. The
//! table does not outlive a reboot (see [`Link`]).

use heapless::Vec;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Entries, Filled, Index, Row, RowIndex};
use oer_portable_values_wire::{Error, Writer};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dhcp::{
    self, DhcpError, DhcpMessage, ElapsedSeconds, Fixed, Flags, HEADER_LEN, HardwareType,
    MessageType, Op, OptionCode, Seconds,
};

use super::{DNS_SERVERS, INFINITE, MessageLength, Servers};
use crate::interface::{Ipv4, is_unicast};
use crate::serial::{Serial, Serials};

/// Replies owed at once to clients that have a place: as many as the frames
/// one turn of the service takes in. A reply past them is dropped, and its
/// client asks again, RFC 2131, 4.1.
const REPLIES: usize = 8;
/// Addresses probed at once: their OFFERs are replies, so no more of them. A
/// DISCOVER past them takes nothing, and its client asks again.
const PROBES: usize = REPLIES;
/// An option's length is one octet, RFC 2132, 2: the longest identifier.
const IDENTIFIER: usize = 255;
/// RFC 2132, 9.14: the shortest identifier.
const IDENTIFIER_LEAST: usize = 2;

/// Who else may serve this link: what the server does with a client that asks
/// to keep an address the table knows nothing of, as after a reboot of ours.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Link {
    /// Other servers may: such a client gets no answer, RFC 2131, 4.3.2.
    #[default]
    OthersMayServe,
    /// This server alone: such a client keeps its address when it is free
    /// here, and hears a NAK otherwise: `LeaseTable::without_record` says
    /// where this parts from RFC 2131, 4.3.2.
    WeAloneServe,
}

/// Whether an address is asked for on the link before a client that has no
/// record of it is offered it.
///
/// SOURCE: RFC 2131, 2.2: "the allocating server SHOULD probe the reused
/// address before allocating the address"; 3.1 (2): "Servers SHOULD be
/// implemented so that network administrators MAY choose to disable probes of
/// newly allocated addresses". The probe is an ARP request, which a host
/// answers whatever it filters of ICMP. 3.1 (4) and 3.2 (2) have no address
/// checked at a REQUEST.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Probe {
    /// It is offered at once.
    Never,
    /// One request goes out, and an answer within this long from then keeps
    /// the address from the client. The OFFER waits as long, so a station that
    /// sleeps longer is not heard.
    Wait(Duration),
}

/// How long a lease is: whole seconds, at least one, and not RFC 2131, 3.3's
/// infinity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LeaseTime(u32);

impl LeaseTime {
    /// `secs` seconds: none of zero, or of infinity.
    pub const fn from_secs(secs: u32) -> Option<Self> {
        if secs == 0 || secs == INFINITE {
            None
        } else {
            Some(Self(secs))
        }
    }

    const fn duration(self) -> Duration {
        Duration::from_secs(self.0)
    }

    /// As an option carries it.
    const fn told(self) -> Seconds {
        Seconds::from_bytes([0; 4]).with_value(self.0)
    }

    /// What is left at `now` of a lease until `until`: none when less than a
    /// second is.
    fn left(now: Instant, until: Instant) -> Option<Self> {
        let secs = until.saturating_duration_since(now).whole_secs();
        u32::try_from(secs).ok().and_then(Self::from_secs)
    }
}

/// What a server gives and for how long: every value is its composition's.
#[derive(Clone, Copy, Debug)]
pub struct Serving {
    /// The interface's own address and prefix, and the way it goes beyond
    /// its network itself.
    pub address: Ipv4,
    /// The first address leased; the table's length says how many follow.
    pub first: Ipv4Address,
    /// The router clients are told, RFC 2132, 3.5.
    pub router: Option<Ipv4Address>,
    /// The domain name servers clients are told, RFC 2132, 3.8.
    pub servers: Servers,
    pub lease: LeaseTime,
    /// How long an offer holds its address for its client.
    pub offer: Duration,
    /// How long after its end a lease still keeps its address from others: a
    /// client's clock may run behind ours, RFC 2131, 3.3.
    pub kept: Duration,
    /// How long an address found in use rests: one a client declined,
    /// RFC 2131, 4.3.3, or one a probe was answered for.
    pub declined: Duration,
    pub probe: Probe,
    pub link: Link,
}

/// Terms that cannot be served.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TermsRefused {
    /// The range is not wholly hosts of the interface's network, or holds the
    /// interface's own address or the router's.
    Range,
    /// The interface's own address is no host's of its network.
    Address,
    /// The router is no host of the interface's network.
    Router,
}

/// The most addresses a server leases: the longest [`Row`].
const MOST_LEASES: usize = 64;

/// Checked terms for a table of `PLACES` addresses.
#[derive(Clone, Copy, Debug)]
pub struct Terms<const PLACES: usize>(Serving);

impl<const PLACES: usize> Terms<PLACES> {
    /// `serving`, over the `PLACES` addresses from its first.
    ///
    /// # Errors
    /// [`TermsRefused`].
    pub const fn new(serving: Serving) -> Result<Self, TermsRefused> {
        const {
            if PLACES == 0 || PLACES > MOST_LEASES {
                panic!("a server leases 1 to 64 addresses");
            }
        }
        let ipv4 = &serving.address;
        if !is_host(ipv4, ipv4.address()) {
            return Err(TermsRefused::Address);
        }
        let first = serving.first.bits();
        let Some(last) = first.checked_add(const { Index::<PLACES>::clamped(PLACES).to_u32() })
        else {
            return Err(TermsRefused::Range);
        };
        // The first and the last are hosts of one network, so all between
        // them are.
        if !is_host(ipv4, serving.first) || !is_host(ipv4, Ipv4Address::from_bits(last)) {
            return Err(TermsRefused::Range);
        }
        let own = ipv4.address().bits();
        if first <= own && own <= last {
            return Err(TermsRefused::Range);
        }
        if let Some(router) = serving.router {
            if !is_host(ipv4, router) {
                return Err(TermsRefused::Router);
            }
            if first <= router.bits() && router.bits() <= last {
                return Err(TermsRefused::Range);
            }
        }
        Ok(Self(serving))
    }
}

/// Whether `address` may be a host's on `ipv4`'s network.
const fn is_host(ipv4: &Ipv4, address: Ipv4Address) -> bool {
    is_unicast(address)
        && ipv4.on_link(address)
        && !ipv4.is_network(address)
        && !ipv4.is_directed_broadcast(address)
}

/// How a client's hardware address stands in a message: 'htype', 'hlen' and
/// 'chaddr', RFC 2131, 2.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Hardware {
    kind: HardwareType,
    length: u8,
    octets: [u8; 16],
}

impl Hardware {
    /// The fields as one name: the type, the length and the whole address.
    const fn name(&self) -> [u8; 18] {
        let mut name = [0; 18];
        let [kind, length, octets @ ..] = &mut name;
        *kind = self.kind.value();
        *length = self.length;
        *octets = self.octets;
        name
    }

    /// The station a frame reaches the client at: an individual Ethernet
    /// address.
    fn station(&self) -> Option<IndividualAddress> {
        let octets = self.octets.first_chunk::<{ Eui48::LEN }>()?;
        if self.kind != HardwareType::ETHERNET || usize::from(self.length) != Eui48::LEN {
            return None;
        }
        IndividualAddress::for_interface(Eui48::new(*octets)).ok()
    }
}

/// What names a client, RFC 2131, 4.2.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Naming {
    /// The identifier its message carries.
    Identifier,
    /// Its hardware address, as [`Hardware::name`] writes it.
    Hardware,
}

/// Who a message is from.
#[derive(Clone, Copy, Debug)]
struct Client<'a> {
    by: Naming,
    name: &'a [u8],
}

/// A client a place knows, whole: a shortened identifier could make two
/// clients one, and a reply returns it as it came, RFC 6842, 3.
#[derive(Debug)]
struct Identity {
    by: Naming,
    name: Vec<u8, IDENTIFIER>,
}

impl Identity {
    /// Nobody's yet: a place that is to have a client begins so, and its name is written there.
    const fn nobody() -> Self {
        Self {
            by: Naming::Hardware,
            name: Vec::new(),
        }
    }

    /// It is `client`'s, copied: the frame that it was read from goes back to its port. No more than its name is copied.
    fn names(&mut self, client: &Client<'_>) {
        self.by = client.by;
        self.name.clear();
        // An option holds no more than this, so none is refused.
        if self.name.extend_from_slice(client.name).is_err() {
            self.name.clear();
        }
    }

    /// Whose it is.
    fn client(&self) -> Client<'_> {
        Client {
            by: self.by,
            name: &self.name,
        }
    }

    /// The identifier a reply returns, if the client sent one.
    fn identifier(&self) -> Option<&[u8]> {
        match self.by {
            Naming::Identifier => Some(&self.name),
            Naming::Hardware => None,
        }
    }

    fn is(&self, client: &Client<'_>) -> bool {
        self.by == client.by && self.name == client.name
    }
}

/// What holds one address, with what exists there.
#[derive(Debug)]
enum Lease {
    /// Nothing ever did, or what did gave it up.
    Free,
    /// An offer, or what a probe holds for one; it ends by itself.
    Offered { client: Identity, until: Instant },
    /// A lease. Past its end it is the client's previous address, which it is
    /// offered again, RFC 2131, 4.3.1, until another client needs it.
    Bound { client: Identity, until: Instant },
    /// The address is in use: a client found it so, RFC 2131, 4.3.3, or a
    /// probe did.
    Declined { until: Instant },
}

impl Lease {
    const fn client(&self) -> Option<&Identity> {
        match self {
            Self::Offered { client, .. } | Self::Bound { client, .. } => Some(client),
            Self::Free | Self::Declined { .. } => None,
        }
    }

    /// It is offered to `client` until then.
    fn offers(&mut self, client: &Client<'_>, until: Instant) {
        *self = Self::Offered {
            client: Identity::nobody(),
            until,
        };
        self.is_of(client);
    }

    /// It is leased to `client` until then.
    fn binds(&mut self, client: &Client<'_>, until: Instant) {
        *self = Self::Bound {
            client: Identity::nobody(),
            until,
        };
        self.is_of(client);
    }

    fn is_of(&mut self, client: &Client<'_>) {
        if let Self::Offered { client: held, .. } | Self::Bound { client: held, .. } = self {
            held.names(client);
        }
    }
}

/// One address's place in the table.
#[derive(Debug)]
pub struct LeasePlace(Lease);

impl LeasePlace {
    /// A place nothing holds.
    pub const fn new() -> Self {
        Self(Lease::Free)
    }
}

impl Default for LeasePlace {
    fn default() -> Self {
        Self::new()
    }
}

/// How free an address is for a client that does not hold it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Room {
    Free,
    /// A lease ended then and is no longer kept: another client's previous
    /// address, given last, the one that ended first before the others.
    Ended(Instant),
    Held,
}

/// What of a request its replies return, RFC 2131, Table 3.
#[derive(Clone, Copy, Debug)]
struct Asked {
    xid: u32,
    flags: Flags,
    ciaddr: Ipv4Address,
    hardware: Hardware,
}

/// What a reply says.
#[derive(Clone, Copy, Debug)]
enum Answer {
    /// The place's address, for this long.
    Offer(LeaseTime),
    Ack(LeaseTime),
    Nak,
    /// An INFORM's ACK: the parameters without a lease, RFC 2131, 4.3.5.
    Parameters,
}

/// A reply owed to a client that has a place.
#[derive(Clone, Copy, Debug)]
struct Owed {
    serial: Serial,
    place: RowIndex,
    answer: Answer,
    asked: Asked,
}

/// A probe of a place's address, for the client the place is held for.
#[derive(Clone, Copy, Debug)]
struct Probing {
    serial: Serial,
    place: RowIndex,
    /// The client's last DISCOVER, which the OFFER answers.
    asked: Asked,
    step: ProbeStep,
}

/// Where a probe stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProbeStep {
    /// Its request is owed to the port.
    Asking,
    /// The port took the request: an answer counts until then.
    Hearing(Instant),
}

/// A reply owed to a client without a place: a NAK or an INFORM's ACK.
#[derive(Debug)]
struct Stray {
    serial: Serial,
    answer: Answer,
    asked: Asked,
    client: Identity,
}

/// A server's memory, which its composition lends it: the terms, a place an
/// address, and the replies owed.
///
/// ```
/// use oer_portable_time_values::Duration;
/// use oer_protocols_network_core::{
///     Ipv4, LeaseTable, LeaseTime, Link, PrefixLength, Probe, Servers, Serving, Terms,
/// };
/// use oer_protocols_network_wire::address::Ipv4Address;
///
/// const ADDRESS: Ipv4Address = Ipv4Address::new([192, 0, 2, 1]);
/// const TERMS: Terms<8> = {
///     let Ok(address) = Ipv4::new(ADDRESS, PrefixLength::constant::<24>(), None) else {
///         panic!("an address without a gateway")
///     };
///     let Some(lease) = LeaseTime::from_secs(3600) else {
///         panic!("a lease of an hour")
///     };
///     let Ok(terms) = Terms::new(Serving {
///         address,
///         first: Ipv4Address::new([192, 0, 2, 100]),
///         router: Some(ADDRESS),
///         servers: Servers::of([ADDRESS]),
///         lease,
///         offer: Duration::from_secs(30),
///         kept: Duration::from_secs(60),
///         declined: Duration::from_secs(600),
///         probe: Probe::Wait(Duration::from_millis(500)),
///         link: Link::OthersMayServe,
///     }) else {
///         panic!("a range of hosts")
///     };
///     terms
/// };
/// let mut table: LeaseTable<8> = LeaseTable::new(TERMS);
/// let _server = table.server();
/// ```
#[derive(Debug)]
pub struct LeaseTable<const PLACES: usize> {
    serving: Serving,
    owed: Vec<Owed, REPLIES>,
    probes: Vec<Probing, PROBES>,
    /// What is owed to a client without a place: its name lies here until the port took the reply. There is one, for a NAK or
    /// an INFORM is rare, and a client that heard nothing asks again.
    stray: Option<Stray>,
    places: [LeasePlace; PLACES],
}

impl<const PLACES: usize> LeaseTable<PLACES> {
    /// An empty table of `terms`.
    pub const fn new(terms: Terms<PLACES>) -> Self {
        Self {
            serving: terms.0,
            owed: Vec::new(),
            probes: Vec::new(),
            stray: None,
            places: [const { LeasePlace::new() }; PLACES],
        }
    }

    /// The server over this table: one at a time. What the table holds stays
    /// in it, so the next server goes on with its leases.
    pub fn server(&mut self) -> Server<'_>
    where
        Entries<PLACES>: Filled<PLACES>,
    {
        let Self {
            serving,
            owed,
            probes,
            stray,
            places,
        } = self;
        Server(Leases {
            serving,
            owed,
            probes,
            stray,
            places: Row::new(places),
        })
    }
}

/// A DHCP server: the handle of its table.
#[derive(Debug)]
pub struct Server<'m>(Leases<'m>);

/// A [`LeaseTable`] of any length, lent.
#[derive(Debug)]
struct Leases<'m> {
    serving: &'m Serving,
    owed: &'m mut Vec<Owed, REPLIES>,
    probes: &'m mut Vec<Probing, PROBES>,
    stray: &'m mut Option<Stray>,
    /// A place an address, from the range's first on.
    places: Row<'m, LeasePlace>,
}

/// The server of an interface that has none: it has no value, so a core of
/// this type holds nothing of a server.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoServer {}

/// What the server tells of a message it took or did not answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServerEvent {
    /// A client found this address in use: it rests, RFC 2131, 4.3.3.
    Declined(Ipv4Address),
    /// A probe of this address was answered: it rests, and its client is
    /// offered another.
    InUse(Ipv4Address),
    /// No address is left for a DISCOVER.
    Exhausted,
    /// A client asks to keep an address the table has no record of, and other
    /// servers may know it: no answer, RFC 2131, 4.3.2.
    NoRecord,
    /// The replies owed or the probes are at their bound: the client asks
    /// again.
    Busy,
    /// Not a DHCP message, RFC 2131, 2.
    Malformed(DhcpError),
    /// 'op' is not BOOTREQUEST.
    NotRequest,
    /// Through a relay agent, which this server has none of: it serves its
    /// own link alone.
    Relayed,
    /// Options this codec would read in part only: overloaded into 'sname'
    /// and 'file' (RFC 2131, 4.1), or an identifier in several pieces
    /// (RFC 3396, 5).
    Options,
    /// Neither an identifier nor a hardware address names the client.
    Nobody,
    /// Not a message of a client to a server, or one whose fields contradict
    /// RFC 2131, Table 5.
    Unexpected,
}

/// What a REQUEST asks, by RFC 2131, Table 4, and whom.
#[derive(Clone, Copy, Debug)]
enum Request {
    /// Of this server by name: SELECTING, by our identifier, or RENEWING, by
    /// unicast to us.
    Ours { address: Ipv4Address, step: Step },
    /// Of whichever server knows: INIT-REBOOT.
    Verify(Ipv4Address),
    /// Of whichever server knows: REBINDING.
    Rebind(Ipv4Address),
    /// SELECTING another server.
    Another,
}

/// What a REQUEST that names this server follows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// An OFFER.
    Offer,
    /// A lease, which it extends.
    Lease,
}

/// How a message came, by its IP destination.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cast {
    /// To the interface's address.
    Unicast,
    Broadcast,
}

/// What the server owes the port, as the core lists it.
#[derive(Clone, Copy, Debug)]
pub struct Due {
    pub(crate) serial: Serial,
    pub(crate) frame: DueFrame,
}

/// What a frame owed is.
#[derive(Clone, Copy, Debug)]
pub(crate) enum DueFrame {
    /// A reply, to the station `peer`.
    Reply { peer: Eui48 },
    /// An ARP request, to every station.
    Probe,
}

/// Where a reply goes, RFC 2131, 4.1: its IP destination and its station.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Way {
    pub(crate) destination: Ipv4Address,
    pub(crate) peer: Eui48,
}

/// One reply, over the table it is read from.
#[derive(Clone, Copy, Debug)]
pub struct Reply<'a> {
    serving: &'a Serving,
    asked: &'a Asked,
    answer: Answer,
    /// The client's address, for an offer or a lease.
    address: Ipv4Address,
    client: &'a Identity,
}

impl Answer {
    const fn kind(self) -> MessageType {
        match self {
            Self::Offer(_) => MessageType::Offer,
            Self::Ack(_) | Self::Parameters => MessageType::Ack,
            Self::Nak => MessageType::Nak,
        }
    }

    const fn lease(self) -> Option<LeaseTime> {
        match self {
            Self::Offer(lease) | Self::Ack(lease) => Some(lease),
            Self::Nak | Self::Parameters => None,
        }
    }
}

impl Reply<'_> {
    /// Where it goes, RFC 2131, 4.1. No ARP is asked: a client has no address
    /// to answer for before its ACK, and 'chaddr' is where it is.
    fn way(&self) -> Way {
        const BROADCAST: Way = Way {
            destination: Ipv4Address::BROADCAST,
            peer: Eui48::BROADCAST,
        };
        let Some(peer) = self.asked.hardware.station() else {
            return BROADCAST;
        };
        let to = |destination| Way {
            destination,
            peer: peer.get(),
        };
        match self.answer {
            Answer::Nak => BROADCAST,
            Answer::Offer(_) | Answer::Ack(_) | Answer::Parameters
                if self.asked.ciaddr != Ipv4Address::UNSPECIFIED =>
            {
                to(self.asked.ciaddr)
            }
            Answer::Offer(_) | Answer::Ack(_) | Answer::Parameters
                if self.asked.flags.broadcast() =>
            {
                BROADCAST
            }
            Answer::Offer(_) | Answer::Ack(_) | Answer::Parameters => to(self.address),
        }
    }

    /// The options in the order they are written, each to `each`: RFC 2131,
    /// Table 3. T1 and T2 are left to their defaults, 4.4.5.
    fn options(&self, mut each: impl FnMut(OptionCode, &[u8])) {
        let ipv4 = &self.serving.address;
        each(OptionCode::MESSAGE_TYPE, &[self.answer.kind().encoding()]);
        each(OptionCode::SERVER_IDENTIFIER, ipv4.address().as_octets());
        if let Some(lease) = self.answer.lease() {
            each(OptionCode::LEASE_TIME, &lease.told().to_bytes());
        }
        if !matches!(self.answer, Answer::Nak) {
            each(OptionCode::SUBNET_MASK, ipv4.mask().as_octets());
            if let Some(router) = &self.serving.router {
                each(OptionCode::ROUTER, router.as_octets());
            }
            let servers = self.serving.servers.as_slice();
            let octets: [_; DNS_SERVERS] = core::array::from_fn(|index| {
                servers
                    .get(index)
                    .map_or([0; Ipv4Address::LEN], |server| server.octets())
            });
            if let Some(told) = octets.get(..servers.len()).filter(|told| !told.is_empty()) {
                each(OptionCode::DOMAIN_NAME_SERVER, told.as_flattened());
            }
        }
        if let Some(identifier) = self.client.identifier() {
            each(OptionCode::CLIENT_IDENTIFIER, identifier);
        }
    }
}

/// What a reply of a server is to the core: its octets and its way.
pub trait ServerReply {
    fn length(&self) -> MessageLength;
    fn source(&self) -> Ipv4Address;
    fn route(&self) -> Way;
    fn write(&self, writer: &mut Writer<'_>) -> Result<(), Error>;
}

impl ServerReply for Reply<'_> {
    fn length(&self) -> MessageLength {
        let mut length = HEADER_LEN.saturating_add(1);
        self.options(|_, data| length = length.saturating_add(2).saturating_add(data.len()));
        // The longest is shown to fit, below.
        MessageLength::clamped(length)
    }

    fn source(&self) -> Ipv4Address {
        self.serving.address.address()
    }

    fn route(&self) -> Way {
        self.way()
    }

    /// RFC 2131, Table 3.
    fn write(&self, writer: &mut Writer<'_>) -> Result<(), Error> {
        let Asked {
            xid,
            flags,
            ciaddr,
            hardware,
        } = *self.asked;
        Fixed {
            op: Op::Reply,
            htype: hardware.kind,
            hlen: hardware.length,
            hops: 0,
            xid,
            secs: ElapsedSeconds::ZERO,
            flags,
            ciaddr: match self.answer {
                Answer::Ack(_) | Answer::Parameters => ciaddr,
                Answer::Offer(_) | Answer::Nak => Ipv4Address::UNSPECIFIED,
            },
            yiaddr: self.address,
            siaddr: Ipv4Address::UNSPECIFIED,
            giaddr: Ipv4Address::UNSPECIFIED,
            chaddr: hardware.octets,
        }
        .write(writer)?;
        let mut written = Ok(());
        self.options(|code, data| {
            if written.is_ok() {
                written = dhcp::write_option(writer, code, data);
            }
        });
        written?;
        dhcp::write_end(writer)
    }
}

impl Leases<'_> {
    fn place(&self, index: RowIndex) -> &Lease {
        &self.places.entry(index).0
    }

    fn set(&mut self, index: RowIndex, lease: Lease) {
        self.places.slot(index).0 = lease;
    }

    /// The client of `from` is offered `to` until then.
    fn moves(&mut self, from: RowIndex, to: RowIndex, until: Instant) {
        if let Some([LeasePlace(held), LeasePlace(other)]) = self.places.two(from, to)
            && let Some(identity) = held.client()
        {
            other.offers(&identity.client(), until);
        }
    }

    fn address(&self, index: RowIndex) -> Ipv4Address {
        // The terms were checked for the whole range: none of it wraps.
        let behind = u32::try_from(self.places.before(index)).unwrap_or(0);
        Ipv4Address::from_bits(self.serving.first.bits().wrapping_add(behind))
    }

    /// The place of `address`, if the range holds it.
    fn index_of(&self, address: Ipv4Address) -> Option<RowIndex> {
        let offset = address.bits().checked_sub(self.serving.first.bits())?;
        self.places.index(usize::try_from(offset).ok()?)
    }

    fn numbered(&self) -> impl Iterator<Item = (RowIndex, &Lease)> {
        self.places
            .indexed()
            .map(|(index, place)| (index, &place.0))
    }

    /// The one place that knows `client`: every other way to a place of its
    /// own goes through this first.
    fn known(&self, client: &Client<'_>) -> Option<(RowIndex, &Lease)> {
        self.numbered()
            .find(|(_, lease)| lease.client().is_some_and(|identity| identity.is(client)))
    }

    /// How free a place is at `now`, for a client it does not know.
    fn room(&self, now: Instant, lease: &Lease) -> Room {
        match lease {
            Lease::Free => Room::Free,
            Lease::Offered { until, .. } | Lease::Declined { until } if now >= *until => Room::Free,
            Lease::Bound { until, .. } if now >= until.saturating_add(self.serving.kept) => {
                Room::Ended(*until)
            }
            Lease::Offered { .. } | Lease::Declined { .. } | Lease::Bound { .. } => Room::Held,
        }
    }

    /// Whether `address` is of the range and nobody holds it at `now`.
    fn free(&self, now: Instant, address: Ipv4Address) -> Option<RowIndex> {
        let index = self.index_of(address)?;
        let room = self.room(now, self.place(index));
        (room != Room::Held).then_some(index)
    }

    /// The address a new client gets, RFC 2131, 4.3.1: the one it asks for
    /// when nothing remembers it, then the first such, then the one whose
    /// lease ended first. `but` is a place that is none for it.
    fn choose(
        &self,
        now: Instant,
        asked: Option<Ipv4Address>,
        but: Option<RowIndex>,
    ) -> Option<RowIndex> {
        let wanted = asked
            .and_then(|address| self.index_of(address))
            .filter(|index| self.room(now, self.place(*index)) == Room::Free);
        if wanted.is_some() {
            return wanted;
        }
        let mut oldest: Option<(RowIndex, Instant)> = None;
        for (index, lease) in self.numbered().filter(|(index, _)| Some(*index) != but) {
            match self.room(now, lease) {
                Room::Free => return Some(index),
                Room::Ended(at) if oldest.is_none_or(|(_, before)| at < before) => {
                    oldest = Some((index, at));
                }
                Room::Ended(_) | Room::Held => {}
            }
        }
        oldest.map(|(index, _)| index)
    }

    /// Owe `answer` to the client of `place`, in the stead of what it was
    /// owed: it asked again since.
    fn owe(
        &mut self,
        serials: &mut Serials,
        place: RowIndex,
        answer: Answer,
        asked: Asked,
    ) -> Result<(), ServerEvent> {
        self.withdraw(place);
        self.owed
            .push(Owed {
                serial: serials.next(),
                place,
                answer,
                asked,
            })
            .map_err(|_| ServerEvent::Busy)
    }

    /// Forget what `place`'s client was owed, and what was asked for it.
    fn withdraw(&mut self, place: RowIndex) {
        self.owed.retain(|owed| owed.place != place);
        self.probes.retain(|probe| probe.place != place);
    }

    /// Offer `index` to the client it is held for, for a whole lease.
    fn offer(
        &mut self,
        now: Instant,
        serials: &mut Serials,
        index: RowIndex,
        asked: Asked,
    ) -> Result<(), ServerEvent> {
        let holds = now.saturating_add(self.serving.offer);
        if let LeasePlace(Lease::Offered { until, .. }) = self.places.slot(index) {
            *until = holds.max(*until);
        }
        self.owe(serials, index, Answer::Offer(self.serving.lease), asked)
    }

    /// Hold the free `index` for the client that `whose` writes there, offered until the moment that it is given, and ask
    /// for its address on the link first where the terms say so.
    fn allocate(
        &mut self,
        now: Instant,
        serials: &mut Serials,
        index: RowIndex,
        whose: impl FnOnce(&mut Self, Instant),
        asked: Asked,
    ) -> Result<(), ServerEvent> {
        let Probe::Wait(wait) = self.serving.probe else {
            whose(self, now);
            return self.offer(now, serials, index, asked);
        };
        if self.probes.is_full() {
            return Err(ServerEvent::Busy);
        }
        self.withdraw(index);
        let until = now.saturating_add(wait).saturating_add(self.serving.offer);
        whose(self, until);
        self.probes
            .push(Probing {
                serial: serials.next(),
                place: index,
                asked,
                step: ProbeStep::Asking,
            })
            .map_err(|_| ServerEvent::Busy)
    }

    /// The station `from` says that it has `address`: a probe of it is
    /// answered, unless by its own client, which may still have the address.
    fn heard(
        &mut self,
        now: Instant,
        address: Ipv4Address,
        from: IndividualAddress,
        serials: &mut Serials,
    ) -> Result<(), ServerEvent> {
        let answered = self.probes.iter().find(|probe| {
            self.address(probe.place) == address && probe.asked.hardware.station() != Some(from)
        });
        let Some(&Probing { place, asked, .. }) = answered else {
            return Ok(());
        };
        self.withdraw(place);
        let until = now.saturating_add(self.serving.declined);
        // Its client is offered another; with none left it hears nothing now,
        // and its next DISCOVER tells of it.
        let other = match self.place(place) {
            Lease::Offered { .. } => self.choose(now, None, Some(place)),
            Lease::Free | Lease::Bound { .. } | Lease::Declined { .. } => None,
        };
        let offered = match other {
            // The probe that ended left its room to this one.
            Some(other) => self.allocate(
                now,
                serials,
                other,
                |table, until| table.moves(place, other, until),
                asked,
            ),
            None => Ok(()),
        };
        self.set(place, Lease::Declined { until });
        offered?;
        Err(ServerEvent::InUse(address))
    }

    /// Offer each address a probe asked for and nobody answered by `now`;
    /// `tell` hears what is told of it. Longest run: a pass for each probe.
    fn unanswered(
        &mut self,
        now: Instant,
        serials: &mut Serials,
        mut tell: impl FnMut(ServerEvent),
    ) {
        for _ in 0..PROBES {
            let quiet = self
                .probes
                .iter()
                .find(|probe| matches!(probe.step, ProbeStep::Hearing(until) if now >= until));
            let Some(&Probing { place, asked, .. }) = quiet else {
                return;
            };
            if let Err(event) = self.offer(now, serials, place, asked) {
                tell(event);
            }
        }
    }

    /// Owe `answer` to a client without a place.
    fn owe_stray(
        &mut self,
        serials: &mut Serials,
        client: &Client<'_>,
        answer: Answer,
        asked: Asked,
    ) -> Result<(), ServerEvent> {
        if self.stray.is_some() {
            return Err(ServerEvent::Busy);
        }
        *self.stray = Some(Stray {
            serial: serials.next(),
            answer,
            asked,
            client: Identity::nobody(),
        });
        if let Some(stray) = self.stray {
            stray.client.names(client);
        }
        Ok(())
    }

    /// The reply of `serial` is owed no more.
    fn settled(&mut self, serial: Serial) {
        self.owed.retain(|owed| owed.serial != serial);
        if self
            .stray
            .as_ref()
            .is_some_and(|stray| stray.serial == serial)
        {
            *self.stray = None;
        }
    }

    /// Give up the probes `which` names: their places are free, and nobody
    /// was offered them. Longest run: a pass for each probe.
    fn abandon(&mut self, which: impl Fn(&Probing) -> bool) {
        for _ in 0..PROBES {
            let Some(&Probing { place, .. }) = self.probes.iter().find(|probe| which(probe)) else {
                return;
            };
            self.withdraw(place);
            self.set(place, Lease::Free);
        }
    }

    /// Refuse `client`'s address, RFC 2131, 4.3.2.
    fn refuse(
        &mut self,
        serials: &mut Serials,
        client: &Client<'_>,
        asked: Asked,
    ) -> Result<(), ServerEvent> {
        match self.known(client).map(|(index, _)| index) {
            Some(index) => self.owe(serials, index, Answer::Nak, asked),
            None => self.owe_stray(serials, client, Answer::Nak, asked),
        }
    }

    /// Lease `index` to `client` for a whole lease from `now`.
    fn bind(
        &mut self,
        now: Instant,
        serials: &mut Serials,
        index: RowIndex,
        client: &Client<'_>,
        asked: Asked,
    ) -> Result<(), ServerEvent> {
        let until = now.saturating_add(self.serving.lease.duration());
        self.places.slot(index).0.binds(client, until);
        self.owe(serials, index, Answer::Ack(self.serving.lease), asked)
    }

    /// RFC 2131, 4.3.1.
    fn discover(
        &mut self,
        now: Instant,
        serials: &mut Serials,
        client: &Client<'_>,
        message: &DhcpMessage<'_>,
        asked: Asked,
    ) -> Result<(), ServerEvent> {
        let (index, until) = match self.known(client) {
            // Its lease stands as it was: a DISCOVER takes nothing of it and
            // adds nothing to it. It is told the time left, or, when it asks
            // for a time, what a REQUEST will give it.
            Some((index, Lease::Bound { until, .. })) => match LeaseTime::left(now, *until) {
                Some(left) => {
                    let lease = if message.option(OptionCode::LEASE_TIME).is_some() {
                        self.serving.lease
                    } else {
                        left
                    };
                    return self.owe(serials, index, Answer::Offer(lease), asked);
                }
                // This may be a late repeat of the DISCOVER that won the
                // lease, so the offer keeps the address no shorter than the
                // lease's end does.
                None => (index, until.saturating_add(self.serving.kept)),
            },
            // It asks again while its address is probed: the OFFER, when it
            // comes, answers the last it sent.
            Some((index, _)) => {
                if let Some(probe) = self.probes.iter_mut().find(|probe| probe.place == index) {
                    probe.asked = asked;
                    return Ok(());
                }
                (index, now)
            }
            None => {
                let wish = super::address_of(message.option(OptionCode::REQUESTED_ADDRESS));
                let index = self.choose(now, wish, None).ok_or(ServerEvent::Exhausted)?;
                let whose = |table: &mut Self, until| {
                    table.places.slot(index).0.offers(client, until);
                };
                return self.allocate(now, serials, index, whose, asked);
            }
        };
        // The address is the client's own: it is offered with no probe.
        self.places.slot(index).0.offers(client, until);
        self.offer(now, serials, index, asked)
    }

    /// What `message` asks, by RFC 2131, Table 4; none when its fields are of
    /// no state there.
    fn request(&self, message: &DhcpMessage<'_>, cast: Cast) -> Option<Request> {
        let ciaddr = message.fixed.ciaddr;
        let requested = super::address_of(message.option(OptionCode::REQUESTED_ADDRESS));
        let server = message.option(OptionCode::SERVER_IDENTIFIER);
        let holds = ciaddr != Ipv4Address::UNSPECIFIED;
        match server {
            Some(server) => {
                if super::address_of(Some(server))? != self.serving.address.address() {
                    return Some(Request::Another);
                }
                requested.filter(|_| !holds).map(|address| Request::Ours {
                    address,
                    step: Step::Offer,
                })
            }
            None if holds => Some(match cast {
                Cast::Unicast => Request::Ours {
                    address: ciaddr,
                    step: Step::Lease,
                },
                Cast::Broadcast => Request::Rebind(ciaddr),
            }),
            None => requested.map(Request::Verify),
        }
    }

    /// RFC 2131, 4.3.2.
    fn requested(
        &mut self,
        now: Instant,
        serials: &mut Serials,
        client: &Client<'_>,
        message: &DhcpMessage<'_>,
        (cast, asked): (Cast, Asked),
    ) -> Result<(), ServerEvent> {
        let request = self.request(message, cast).ok_or(ServerEvent::Unexpected)?;
        let known = self.known(client);
        match request {
            // 3.1 (4): the client declines our offer; a lease it has stays.
            Request::Another => {
                if let Some((index, Lease::Offered { .. })) = known {
                    self.set(index, Lease::Free);
                    self.withdraw(index);
                }
                Ok(())
            }
            Request::Ours { address, step } => match known {
                Some((index, lease)) if self.address(index) == address => {
                    // A repeated REQUEST after its lease was bound gets the
                    // time left of it, as 4.3.1's OFFER told.
                    if let Lease::Bound { until, .. } = lease
                        && step == Step::Offer
                        && message.option(OptionCode::LEASE_TIME).is_none()
                        && let Some(left) = LeaseTime::left(now, *until)
                    {
                        return self.owe(serials, index, Answer::Ack(left), asked);
                    }
                    self.bind(now, serials, index, client, asked)
                }
                // One client, one place: what it asks is not what it has.
                Some(_) => self.refuse(serials, client, asked),
                None => match self.free(now, address) {
                    Some(index) => self.bind(now, serials, index, client, asked),
                    None => self.refuse(serials, client, asked),
                },
            },
            Request::Verify(address) | Request::Rebind(address) => match known {
                Some((index, Lease::Bound { .. })) if self.address(index) == address => {
                    self.bind(now, serials, index, client, asked)
                }
                // Wrong network, which 4.3.2 has checked before the record.
                _ if matches!(request, Request::Verify(_))
                    && !self.serving.address.on_link(address) =>
                {
                    self.refuse(serials, client, asked)
                }
                Some((_, Lease::Bound { .. })) if matches!(request, Request::Verify(_)) => {
                    self.refuse(serials, client, asked)
                }
                // For a REBINDING client another server's lease of that
                // address may stand beside ours of another.
                _ => self.without_record(now, serials, client, address, asked),
            },
        }
    }

    /// A client asks every server to keep `address`, and this one has no
    /// lease of it: it was made before our reboot, or by another server.
    ///
    /// SOURCE: RFC 2131, 4.3.2: "If the DHCP server has no record of this
    /// client, then it MUST remain silent [...] This behavior is necessary for
    /// peaceful coexistence of non-communicating DHCP servers on the same
    /// wire."
    ///
    /// DEPARTURE: RFC 2131, 4.3.2, has the server silent, by that MUST. Under
    /// [`Link::WeAloneServe`] it answers (the owner's word, 2026-12-22): the reason is
    /// other servers, and the composition says that there are none. Silence
    /// then has a cost: the client goes on with its address until its lease
    /// ends (3.7), and this table, empty since the reboot, may give the same
    /// address to another. So the record is restored where the address is
    /// free, and refused where it is not. (dnsmasq's `dhcp-authoritative` and
    /// Kea's `authoritative` are the same switch.) For a REBINDING client the
    /// same clause leaves it open: a server "MAY extend a client's lease only
    /// if it has local administrative authority to do so".
    fn without_record(
        &mut self,
        now: Instant,
        serials: &mut Serials,
        client: &Client<'_>,
        address: Ipv4Address,
        asked: Asked,
    ) -> Result<(), ServerEvent> {
        match self.serving.link {
            Link::OthersMayServe => Err(ServerEvent::NoRecord),
            Link::WeAloneServe => {
                let offered = match self.known(client) {
                    Some((_, Lease::Bound { .. })) => {
                        return self.refuse(serials, client, asked);
                    }
                    Some((index, _)) => Some(index),
                    None => None,
                };
                let free = offered
                    .filter(|index| self.address(*index) == address)
                    .or_else(|| self.free(now, address));
                let Some(index) = free else {
                    return self.refuse(serials, client, asked);
                };
                // An offer of another address it does not take: one client,
                // one place.
                if let Some(offered) = offered {
                    self.set(offered, Lease::Free);
                    self.withdraw(offered);
                }
                self.bind(now, serials, index, client, asked)
            }
        }
    }

    /// The place a DECLINE or a RELEASE names: the client's own, by our
    /// identifier, RFC 2131, Table 5.
    fn named(
        &self,
        client: &Client<'_>,
        message: &DhcpMessage<'_>,
        address: Option<Ipv4Address>,
    ) -> Option<RowIndex> {
        let server = super::address_of(message.option(OptionCode::SERVER_IDENTIFIER))?;
        let (index, _) = self.known(client)?;
        (server == self.serving.address.address() && Some(self.address(index)) == address)
            .then_some(index)
    }

    /// A client's message, which came as `cast`: what of it is to be told.
    fn input(
        &mut self,
        now: Instant,
        cast: Cast,
        bytes: &[u8],
        serials: &mut Serials,
    ) -> Result<(), ServerEvent> {
        let message = DhcpMessage::parse(bytes).map_err(ServerEvent::Malformed)?;
        let fixed = &message.fixed;
        if fixed.op != Op::Request {
            return Err(ServerEvent::NotRequest);
        }
        if fixed.giaddr != Ipv4Address::UNSPECIFIED {
            return Err(ServerEvent::Relayed);
        }
        let times = |code| {
            message
                .options()
                .filter_map(Result::ok)
                .filter(|(found, _)| *found == code)
                .count()
        };
        if times(OptionCode::OPTION_OVERLOAD) != 0 || times(OptionCode::CLIENT_IDENTIFIER) > 1 {
            return Err(ServerEvent::Options);
        }
        let hardware = Hardware {
            kind: fixed.htype,
            length: fixed.hlen,
            octets: fixed.chaddr,
        };
        let name = hardware.name();
        let client = match message.option(OptionCode::CLIENT_IDENTIFIER) {
            Some(identifier) if identifier.len() < IDENTIFIER_LEAST => {
                return Err(ServerEvent::Nobody);
            }
            Some(identifier) => Client {
                by: Naming::Identifier,
                name: identifier,
            },
            None if !(1..=hardware.octets.len()).contains(&usize::from(hardware.length)) => {
                return Err(ServerEvent::Nobody);
            }
            None => Client {
                by: Naming::Hardware,
                name: &name,
            },
        };
        let asked = Asked {
            xid: fixed.xid,
            flags: fixed.flags,
            ciaddr: fixed.ciaddr,
            hardware,
        };
        match message.message_type() {
            Some(MessageType::Discover) => self.discover(now, serials, &client, &message, asked),
            Some(MessageType::Request) => {
                self.requested(now, serials, &client, &message, (cast, asked))
            }
            // 4.3.3: only the client that was given the address says so.
            Some(MessageType::Decline) => {
                let address = super::address_of(message.option(OptionCode::REQUESTED_ADDRESS));
                let index = self
                    .named(&client, &message, address)
                    .ok_or(ServerEvent::Unexpected)?;
                let until = now.saturating_add(self.serving.declined);
                self.set(index, Lease::Declined { until });
                self.withdraw(index);
                Err(ServerEvent::Declined(self.address(index)))
            }
            // 4.3.4: the client's record stays, for its next DISCOVER.
            Some(MessageType::Release) => {
                let index = self
                    .named(&client, &message, Some(fixed.ciaddr))
                    .ok_or(ServerEvent::Unexpected)?;
                if let LeasePlace(Lease::Bound { until, .. }) = self.places.slot(index) {
                    *until = now.min(*until);
                }
                self.withdraw(index);
                Ok(())
            }
            // 4.3.5: whatever the table knows of the client.
            Some(MessageType::Inform) => {
                if !is_host(&self.serving.address, fixed.ciaddr) {
                    return Err(ServerEvent::Unexpected);
                }
                self.owe_stray(serials, &client, Answer::Parameters, asked)
            }
            Some(
                MessageType::Offer | MessageType::Ack | MessageType::Nak | MessageType::Reserved(_),
            )
            | None => Err(ServerEvent::Unexpected),
        }
    }

    /// The reply of `serial`, over what it is made of.
    fn reply(&self, serial: Serial) -> Option<Reply<'_>> {
        if let Some(stray) = self.stray.as_ref().filter(|stray| stray.serial == serial) {
            return Some(Reply {
                serving: self.serving,
                asked: &stray.asked,
                answer: stray.answer,
                address: Ipv4Address::UNSPECIFIED,
                client: &stray.client,
            });
        }
        let owed = self.owed.iter().find(|owed| owed.serial == serial)?;
        Some(Reply {
            serving: self.serving,
            asked: &owed.asked,
            answer: owed.answer,
            address: match owed.answer {
                Answer::Offer(_) | Answer::Ack(_) => self.address(owed.place),
                Answer::Nak | Answer::Parameters => Ipv4Address::UNSPECIFIED,
            },
            // A change of whose place it is withdraws what is owed there.
            client: self.place(owed.place).client()?,
        })
    }
}

/// The server an interface may have, for the core that holds it: a closed
/// set, [`Server`] and [`NoServer`].
pub trait Serves: sealed::Serves {
    /// The port that such a server has before any socket.
    const PORT: Option<u16>;
}

impl Serves for Server<'_> {
    const PORT: Option<u16> = Some(oer_protocols_network_wire::dhcp::SERVER_PORT);
}
impl Serves for NoServer {
    const PORT: Option<u16> = None;
}

pub(crate) mod sealed {
    use super::{
        Cast, Due, DueFrame, IndividualAddress, Instant, Ipv4, MessageLength, NoServer, Probe,
        ProbeStep, Reply, Serial, Serials, Server, ServerEvent, ServerReply, Way,
    };
    use oer_portable_values_wire::{Error, Writer};
    use oer_protocols_network_wire::address::Ipv4Address;

    /// What the core asks of its server. The names in it are public in
    /// private modules, so nobody outside this crate can call it.
    pub trait Serves: core::fmt::Debug {
        /// A reply, borrowed from the server: a copy of a few references, so
        /// nothing of it lives past the port's answer.
        type Reply<'a>: ServerReply + Copy + core::fmt::Debug
        where
            Self: 'a;

        /// The interface's address.
        fn ipv4(&self) -> &Ipv4;
        /// Take a client's message.
        fn input(
            &mut self,
            now: Instant,
            cast: Cast,
            bytes: &[u8],
            serials: &mut Serials,
        ) -> Result<(), ServerEvent>;
        /// The oldest frame owed after `after`'s serial; with `None`, the
        /// oldest.
        fn due_after(&self, after: Option<Serial>) -> Option<Due>;
        /// The address the probe of `serial` asks for, while its request is
        /// owed.
        fn asks(&self, serial: Serial) -> Option<Ipv4Address>;
        /// The reply of `serial`, while it is owed.
        fn reply(&self, serial: Serial) -> Option<Self::Reply<'_>>;
        /// The port took the frame of `serial` at `now`: a reply is owed no
        /// more, and a probe's wait begins.
        fn went(&mut self, now: Instant, serial: Serial);
        /// The frame of `serial` fits no buffer of the port: a reply is owed
        /// no more, and an address that was not asked for is not offered. The
        /// client asks again, RFC 2131, 4.1.
        fn refused(&mut self, serial: Serial);
        /// The station `from` says that it has `address`.
        fn heard(
            &mut self,
            now: Instant,
            address: Ipv4Address,
            from: IndividualAddress,
            serials: &mut Serials,
        ) -> Result<(), ServerEvent>;
        /// Take what time brings at `now`; `tell` hears what is told of it.
        fn tick(&mut self, now: Instant, serials: &mut Serials, tell: impl FnMut(ServerEvent));
        /// When [`Self::tick`] has something.
        fn deadline(&self) -> Option<Instant>;
        /// Drop what is owed and give up what is probed: a core begins.
        fn rest(&mut self);
    }

    impl Serves for Server<'_> {
        type Reply<'a>
            = Reply<'a>
        where
            Self: 'a;

        fn ipv4(&self) -> &Ipv4 {
            &self.0.serving.address
        }

        #[cold]
        #[inline(never)]
        fn input(
            &mut self,
            now: Instant,
            cast: Cast,
            bytes: &[u8],
            serials: &mut Serials,
        ) -> Result<(), ServerEvent> {
            self.0.input(now, cast, bytes, serials)
        }

        fn due_after(&self, after: Option<Serial>) -> Option<Due> {
            let table = &self.0;
            let asking = table
                .probes
                .iter()
                .filter(|probe| probe.step == ProbeStep::Asking);
            let serial = table
                .owed
                .iter()
                .map(|owed| owed.serial)
                .chain(table.stray.as_ref().map(|stray| stray.serial))
                .chain(asking.clone().map(|probe| probe.serial))
                .filter(|serial| after.is_none_or(|after| *serial > after))
                .min()?;
            let probe = asking.clone().find(|probe| probe.serial == serial);
            let frame = match probe {
                Some(_) => DueFrame::Probe,
                None => {
                    let reply = table.reply(serial)?;
                    DueFrame::Reply {
                        peer: reply.route().peer,
                    }
                }
            };
            Some(Due { serial, frame })
        }

        fn asks(&self, serial: Serial) -> Option<Ipv4Address> {
            let probe = self
                .0
                .probes
                .iter()
                .find(|probe| probe.serial == serial && probe.step == ProbeStep::Asking)?;
            Some(self.0.address(probe.place))
        }

        fn reply(&self, serial: Serial) -> Option<Reply<'_>> {
            self.0.reply(serial)
        }

        fn went(&mut self, now: Instant, serial: Serial) {
            self.0.settled(serial);
            if let Probe::Wait(wait) = self.0.serving.probe
                && let Some(probe) = self
                    .0
                    .probes
                    .iter_mut()
                    .find(|probe| probe.serial == serial)
            {
                probe.step = ProbeStep::Hearing(now.saturating_add(wait));
            }
        }

        fn refused(&mut self, serial: Serial) {
            self.0.settled(serial);
            self.0.abandon(|probe| probe.serial == serial);
        }

        fn heard(
            &mut self,
            now: Instant,
            address: Ipv4Address,
            from: IndividualAddress,
            serials: &mut Serials,
        ) -> Result<(), ServerEvent> {
            self.0.heard(now, address, from, serials)
        }

        fn tick(&mut self, now: Instant, serials: &mut Serials, tell: impl FnMut(ServerEvent)) {
            self.0.unanswered(now, serials, tell);
        }

        fn deadline(&self) -> Option<Instant> {
            self.0
                .probes
                .iter()
                .filter_map(|probe| match probe.step {
                    ProbeStep::Asking => None,
                    ProbeStep::Hearing(until) => Some(until),
                })
                .min()
        }

        fn rest(&mut self) {
            self.0.owed.clear();
            self.0.abandon(|_| true);
            *self.0.stray = None;
        }
    }

    impl Serves for NoServer {
        type Reply<'a> = Self;

        fn ipv4(&self) -> &Ipv4 {
            match *self {}
        }

        fn input(
            &mut self,
            _: Instant,
            _: Cast,
            _: &[u8],
            _: &mut Serials,
        ) -> Result<(), ServerEvent> {
            match *self {}
        }

        fn due_after(&self, _: Option<Serial>) -> Option<Due> {
            match *self {}
        }

        fn reply(&self, _: Serial) -> Option<Self> {
            match *self {}
        }

        fn asks(&self, _: Serial) -> Option<Ipv4Address> {
            match *self {}
        }

        fn went(&mut self, _: Instant, _: Serial) {
            match *self {}
        }

        fn refused(&mut self, _: Serial) {
            match *self {}
        }

        fn heard(
            &mut self,
            _: Instant,
            _: Ipv4Address,
            _: IndividualAddress,
            _: &mut Serials,
        ) -> Result<(), ServerEvent> {
            match *self {}
        }

        fn tick(&mut self, _: Instant, _: &mut Serials, _: impl FnMut(ServerEvent)) {
            match *self {}
        }

        fn deadline(&self) -> Option<Instant> {
            match *self {}
        }

        fn rest(&mut self) {
            match *self {}
        }
    }

    impl ServerReply for NoServer {
        fn length(&self) -> MessageLength {
            match *self {}
        }

        fn source(&self) -> Ipv4Address {
            match *self {}
        }

        fn route(&self) -> Way {
            match *self {}
        }

        fn write(&self, _: &mut Writer<'_>) -> Result<(), Error> {
            match *self {}
        }
    }
}

/// The longest reply fits what every client takes: type, server, lease,
/// mask, router, domain name servers, identifier, end.
const _: () = {
    const ADDRESS: usize = 2 + Ipv4Address::LEN;
    const LONGEST: usize =
        HEADER_LEN + 3 + 4 * ADDRESS + 2 + DNS_SERVERS * Ipv4Address::LEN + 2 + IDENTIFIER + 1;
    if MessageLength::new(LONGEST).is_err() {
        panic!("the longest reply fits a datagram of 576 octets");
    }
};
