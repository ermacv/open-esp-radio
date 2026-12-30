//! What the device is put through.

use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_network_core::{
    Arrival, Brand, ClosedWindow, Coalesce, ConnectionId, ConnectionOptions, Ending, KeepAlive,
    Progress, Read, Remote, SocketId, WindowBlocks,
};
use oer_protocols_network_wire::icmp::{Echo, IcmpCode, MessageType};
use oer_protocols_network_wire::ip::{Dscp, IpProtocol, Ipv4Fields, Ipv4Header};

use crate::host::{ADDRESS, Case, Device, Host, OURS, SIZE, STATION, WINDOW};

/// The echoes of the device (RFC 862).
const ECHO: Remote = Remote {
    address: ADDRESS,
    port: 7,
};
/// Where the host's datagrams come from.
const PORT: u16 = 40_000;
/// Long enough for a lease and its questions; a round trip takes some
/// milliseconds.
const PATIENCE: Duration = Duration::from_secs(20);
/// Longer than an acknowledgement waits (RFC 9293, 3.8.6.3: less than half a second).
const ACKNOWLEDGED: Duration = Duration::from_millis(500);

/// `length` octets that differ, and from one `salt` to another.
fn octets(length: usize, salt: usize) -> Vec<u8> {
    (0..length)
        .map(|at| (at.wrapping_mul(37) ^ (at >> 8) ^ salt).to_le_bytes()[0])
        .collect()
}

const BEST_EFFORT: Dscp = match Dscp::new(0) {
    Some(dscp) => dscp,
    None => panic!("a code point of six bits"),
};

/// The device leases its address, and is there: a datagram comes back. A device
/// leased in an earlier case of this boot answers at once.
pub struct Leases;

impl<D: Device> Case<D> for Leases {
    /// How long it took.
    type Measured = Duration;

    fn run<'s, B: Brand + 's>(
        &self,
        host: &mut Host<'_, 's, B, D>,
    ) -> Result<Duration, D::Failure> {
        let begun = host.now();
        let socket = echo_socket(host)?;
        let _answers = echoes(host, &socket, &[(8, 1)])?;
        Ok(host.now().saturating_duration_since(begun))
    }
}

/// Datagrams of each length come back as they were, one after another.
pub struct Datagrams {
    pub lengths: &'static [usize],
    /// Of each length.
    pub each: usize,
}

/// The round trips of the datagrams of one length.
pub struct Trips {
    pub length: usize,
    pub took: Vec<Duration>,
}

impl<D: Device> Case<D> for Datagrams {
    type Measured = Vec<Trips>;

    fn run<'s, B: Brand + 's>(
        &self,
        host: &mut Host<'_, 's, B, D>,
    ) -> Result<Vec<Trips>, D::Failure> {
        let sizes: Vec<_> = self
            .lengths
            .iter()
            .map(|length| (*length, self.each))
            .collect();
        let socket = echo_socket(host)?;
        echoes(host, &socket, &sizes)
    }
}

/// The host's socket.
fn echo_socket<'s, B: Brand + 's, D: Device>(
    host: &mut Host<'_, 's, B, D>,
) -> Result<SocketId<B>, D::Failure> {
    host.net
        .open(PORT, BEST_EFFORT)
        .map_err(|_| host.broke("the host has no socket".to_owned()))
}

/// Send `data` to the device's echo.
fn send<'s, B: Brand + 's, D: Device>(
    host: &mut Host<'_, 's, B, D>,
    now: Instant,
    socket: &SocketId<B>,
    data: &[u8],
) {
    if let Ok(mut block) = host.net.pool().take() {
        // One it cannot hold goes empty, and does not come back as it should.
        let _fits = block.fill(data);
        // Nobody hears how it ended.
        while host.net.next_end(&socket.ends(), &()).is_some() {}
        if let Err(refused) = host.net.send(now, socket, ECHO, block, Index::FIRST) {
            host.net.pool().give(refused.block);
        }
    }
}

/// The next datagram from the device's echo.
fn received<'s, B: Brand + 's, D: Device>(
    host: &mut Host<'_, 's, B, D>,
    socket: &SocketId<B>,
) -> Option<Vec<u8>> {
    while let Ok(Some(arrival)) = host.net.receive(socket) {
        if let Arrival::Datagram(datagram) = arrival {
            let data = datagram.block.octets().to_vec();
            host.net.pool().give(datagram.block);
            if datagram.remote == ECHO {
                return Some(data);
            }
        }
    }
    None
}

/// Send `times` datagrams of each length, each once the one before came back.
fn echoes<'s, B: Brand + 's, D: Device>(
    host: &mut Host<'_, 's, B, D>,
    socket: &SocketId<B>,
    sizes: &[(usize, usize)],
) -> Result<Vec<Trips>, D::Failure> {
    let mut trips = Vec::new();
    for (length, times) in sizes {
        let mut took = Vec::new();
        for time in 0..*times {
            let data = octets(*length, time);
            let sent = host.now();
            let mut again = sent;
            host.until(
                &format!("echo of {length} octets"),
                PATIENCE,
                |host, now| {
                    // A device that has no address yet hears nothing: ask again.
                    if now >= again {
                        again = now.saturating_add(Duration::from_millis(500));
                        send(host, now, socket, &data);
                    }
                    while let Some(came) = received(host, socket) {
                        if came == data {
                            return Some(());
                        }
                    }
                    None
                },
            )?;
            took.push(host.now().saturating_duration_since(sent));
        }
        trips.push(Trips {
            length: *length,
            took,
        });
    }
    Ok(trips)
}

/// Datagrams that come while nobody takes the answers wait for their turn: each
/// comes back once the host takes them, in their order.
pub struct Burst {
    /// No more than the device has room for: on the wire, in its commands and in
    /// its blocks together.
    pub datagrams: usize,
}

impl<D: Device> Case<D> for Burst {
    type Measured = ();

    fn run<'s, B: Brand + 's>(&self, host: &mut Host<'_, 's, B, D>) -> Result<(), D::Failure> {
        let socket = echo_socket(host)?;
        let _leased = echoes(host, &socket, &[(8, 1)])?;
        let mut waits = std::collections::VecDeque::new();
        for salt in 1..=self.datagrams {
            let data = octets(100, salt);
            let now = host.now();
            send(host, now, &socket, &data);
            // Each is on the wire before the next: the host's socket has fewer
            // places than the burst.
            host.pour()?;
            waits.push_back(data);
        }
        host.until("whole burst", PATIENCE, |host, _| {
            while let Some(data) = received(host, &socket) {
                if waits.front() == Some(&data) {
                    waits.pop_front();
                }
            }
            waits.is_empty().then_some(())
        })
    }
}

/// A stream comes back octet by octet, and the connection ends on both sides
/// with all of it acknowledged.
pub struct Stream {
    pub octets: usize,
}

impl<D: Device> Case<D> for Stream {
    /// How long it took, from the opening to the end.
    type Measured = Duration;

    fn run<'s, B: Brand + 's>(
        &self,
        host: &mut Host<'_, 's, B, D>,
    ) -> Result<Duration, D::Failure> {
        // It is leased, and knows our station.
        let socket = echo_socket(host)?;
        let _answers = echoes(host, &socket, &[(8, 1)])?;
        let sent = octets(self.octets, 0);
        let begun = host.now();
        let connection = opened(host)?;
        let mut stream = Echoed {
            sent: &sent,
            written: 0,
            read: 0,
            half: Half::Open,
        };
        let end = host.until("end of the stream", PATIENCE, |host, now| {
            stream.step(host, now, &connection)
        })?;
        let end = end.map_err(|what| host.broke(what))?;
        if end != Ending::Finished {
            return Err(host.broke(format!(
                "the stream ended {end:?}: written {}, read {}",
                stream.written, stream.read
            )));
        }
        // Its place in the host's core goes with the core.
        drop(host.net.take_end(connection));
        Ok(host.now().saturating_duration_since(begun))
    }
}

/// Open a connection to the echo of streams.
fn opened<'s, B: Brand + 's, D: Device>(
    host: &mut Host<'_, 's, B, D>,
) -> Result<ConnectionId<B>, D::Failure> {
    let now = host.now();
    let options = ConnectionOptions {
        dscp: BEST_EFFORT,
        coalesce: Coalesce::Never,
        user_timeout: PATIENCE,
        closed_window: ClosedWindow::Forever,
        keep_alive: KeepAlive::Never,
    };
    const OURS: WindowBlocks = match WindowBlocks::new(WINDOW) {
        Some(window) => window,
        None => panic!("a window has a block"),
    };
    host.net
        .connect(now, ECHO, options, OURS)
        .map_err(|_| host.broke("the host has no connection".to_owned()))
}

/// A host opens a stream, has a little of it back, acknowledges that, and is gone without a word.
pub struct Vanishes;

impl<D: Device> Case<D> for Vanishes {
    type Measured = ();

    fn run<'s, B: Brand + 's>(&self, host: &mut Host<'_, 's, B, D>) -> Result<(), D::Failure> {
        let socket = echo_socket(host)?;
        let _answers = echoes(host, &socket, &[(8, 1)])?;
        let sent = octets(16, 0);
        let connection = opened(host)?;
        let mut stream = Echoed {
            sent: &sent,
            written: 0,
            read: 0,
            // Its end is never said.
            half: Half::Finished,
        };
        host.until("a little of a stream", PATIENCE, |host, now| {
            let ended = stream.step(host, now, &connection);
            (ended.is_some() || stream.read == sent.len()).then_some(())
        })?;
        // It acknowledges what it has, so the device waits for nothing that TCP would miss.
        let told = host.now().saturating_add(ACKNOWLEDGED);
        host.until("time to acknowledge", PATIENCE, |_, now| {
            (now >= told).then_some(())
        })
    }
}

/// Our half of the connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Half {
    Open,
    /// We said that this was all.
    Finished,
}

/// A stream on its way there and back.
struct Echoed<'a> {
    sent: &'a [u8],
    written: usize,
    read: usize,
    half: Half,
}

impl Echoed<'_> {
    /// Write and read what goes now. The connection's end once all came back, or
    /// why it cannot.
    fn step<'s, B: Brand + 's, D: Device>(
        &mut self,
        host: &mut Host<'_, 's, B, D>,
        now: Instant,
        connection: &ConnectionId<B>,
    ) -> Option<Result<Ending, String>> {
        while let Ok(Read::Text(text)) = host.net.read(connection) {
            let came = text.octets();
            let expected = self
                .sent
                .get(self.read..self.read.saturating_add(came.len()));
            let same = expected == Some(came);
            self.read = self.read.saturating_add(came.len());
            host.net.pool().give(text.into_block());
            if !same {
                return Some(Err(format!("other octets came back by {}", self.read)));
            }
        }
        match host.net.progress(connection) {
            Progress::Open { .. } => self.write(host, now, connection),
            Progress::Ended(end) if self.read == self.sent.len() => return Some(Ok(end.ending)),
            Progress::Ended(end) => {
                return Some(Err(format!(
                    "{:?} with {} of {} octets back",
                    end.ending,
                    self.read,
                    self.sent.len()
                )));
            }
            Progress::Opening => {}
        }
        None
    }

    fn write<'s, B: Brand + 's, D: Device>(
        &mut self,
        host: &mut Host<'_, 's, B, D>,
        now: Instant,
        connection: &ConnectionId<B>,
    ) {
        while let Some(left) = self
            .sent
            .get(self.written..)
            .filter(|left| !left.is_empty())
            && let Ok(mut block) = host.net.pool().take()
        {
            let next = left.get(..SIZE).unwrap_or(left);
            let _fits = block.fill(next);
            if let Err(refused) = host.net.write(now, connection, block) {
                host.net.pool().give(refused.block);
                return;
            }
            self.written = self.written.saturating_add(next.len());
        }
        if self.written == self.sent.len() && self.half == Half::Open {
            host.net.finish(now, connection);
            self.half = Half::Finished;
        }
    }
}

/// The device answers an ICMP echo request with its data (RFC 1122, 3.2.2.6).
pub struct Pings {
    pub lengths: &'static [usize],
}

impl<D: Device> Case<D> for Pings {
    /// The time of each round trip.
    type Measured = Vec<Duration>;

    fn run<'s, B: Brand + 's>(
        &self,
        host: &mut Host<'_, 's, B, D>,
    ) -> Result<Vec<Duration>, D::Failure> {
        let socket = echo_socket(host)?;
        let _answers = echoes(host, &socket, &[(8, 1)])?;
        let station = station_of(&host.frames_heard())
            .ok_or_else(|| host.broke("the device's station was not heard".to_owned()))?;
        let mut took = Vec::new();
        for (sequence, length) in (1_u16..).zip(self.lengths) {
            let data = octets(*length, 5);
            let sent = host.now();
            host.send_frame(ping(station, sequence, &data));
            host.until(&format!("ping of {length} octets"), PATIENCE, |host, _| {
                host.frames_heard()
                    .iter()
                    .any(|frame| answers(frame, sequence, &data))
                    .then_some(())
            })?;
            took.push(host.now().saturating_duration_since(sent));
        }
        Ok(took)
    }
}

/// The station whose IPv4 packets come from [`ADDRESS`].
fn station_of(frames: &[Vec<u8>]) -> Option<Eui48> {
    frames.iter().find_map(|frame| {
        let (header, packet) = EthernetHeader::parse(frame).ok()?;
        let ipv4 = Ipv4Header::parse(packet).ok()?;
        (header.ether_type == EtherType::IPV4 && ipv4.source() == ADDRESS).then_some(header.source)
    })
}

/// An echo request of ours in its frame.
fn ping(station: Eui48, sequence: u16, data: &[u8]) -> Vec<u8> {
    let request = Echo {
        kind: MessageType::Echo,
        code: IcmpCode::ECHO,
        checksum: 0,
        identifier: 0x0724,
        sequence,
        data,
    };
    let mut frame = EthernetHeader {
        destination: station,
        source: STATION,
        ether_type: EtherType::IPV4,
    }
    .to_bytes()
    .to_vec();
    let message = request.header(MessageType::Echo);
    let length = message.len().saturating_add(data.len());
    let ipv4 = Ipv4Fields {
        services: BEST_EFFORT.field(),
        total_length: u16::try_from(length.saturating_add(20)).unwrap_or(u16::MAX),
        identification: sequence,
        time_to_live: 64,
        protocol: IpProtocol::ICMP,
        source: OURS,
        destination: ADDRESS,
    };
    frame.extend_from_slice(&ipv4.to_bytes());
    frame.extend_from_slice(&message);
    frame.extend_from_slice(data);
    frame
}

/// Whether `frame` is the device's reply to [`ping`] with the same data.
fn answers(frame: &[u8], sequence: u16, data: &[u8]) -> bool {
    let Ok((_, packet)) = EthernetHeader::parse(frame) else {
        return false;
    };
    let Ok(ipv4) = Ipv4Header::parse(packet) else {
        return false;
    };
    let ours =
        (ipv4.source(), ipv4.destination(), ipv4.protocol()) == (ADDRESS, OURS, IpProtocol::ICMP);
    ours && Echo::parse(ipv4.payload()).is_ok_and(|reply| {
        reply.kind == MessageType::EchoReply && reply.sequence == sequence && reply.data == data
    })
}
