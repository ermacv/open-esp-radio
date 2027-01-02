//! What goes over the link: this host's datagrams and streams to the image's echo, and the pings of a machine of the
//! stand's.

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

use oer_hil_host_harness::{Cause, Failure, Operating, check};

/// The echoes' port (RFC 862).
pub const ECHO: u16 = 7;
/// How long one step of a stream, or one datagram, may take.
const STEP: Duration = Duration::from_secs(10);
/// What a series of pings takes beside its second an echo.
const BESIDE: Duration = Duration::from_secs(30);

/// The round trips of a series of `count` pings, one a second, that the stand sends: those that came back, in microseconds.
pub fn came(pings: Operating, count: u16) -> Result<Vec<u64>, Failure> {
    let given = pings.finished(BESIDE.saturating_add(Duration::from_secs(count.into())))?;
    let replies = given
        .result
        .get("replies")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| Failure::NotJudged(Cause::Stand, "the echoes name no replies".to_owned()))?;
    Ok(replies
        .iter()
        .filter(|reply| reply.get("duplicate") != Some(&serde_json::Value::Bool(true)))
        .filter_map(|reply| reply.get("rtt_us")?.as_u64())
        .collect())
}

fn io(what: &str) -> impl Fn(std::io::Error) -> Failure {
    move |error| Failure::Fail(format!("{what}: {error}"))
}

/// How often an echo of [`steady`] goes, and one of [`quick`].
const PERIOD: Duration = Duration::from_millis(100);
const QUICK_PERIOD: Duration = Duration::from_millis(20);
/// The echoes of [`quick`], and the octets of each.
pub const QUICK: u8 = 100;
const QUICK_OCTETS: usize = 56;

/// `count` datagrams, ten a second, each with its number: the numbers of those that did not come back while
/// the series went, or within a second of it.
pub fn steady(address: Ipv4Addr, count: u32) -> Result<Vec<u32>, Failure> {
    each(address, count, PERIOD)
}

/// The same, one each `period`.
pub fn each(address: Ipv4Addr, count: u32, period: Duration) -> Result<Vec<u32>, Failure> {
    each_from(Ipv4Addr::UNSPECIFIED, address, count, period)
}

/// The same from `own`, one of this host's addresses, which chooses the way.
pub fn each_from(
    own: Ipv4Addr,
    address: Ipv4Addr,
    count: u32,
    period: Duration,
) -> Result<Vec<u32>, Failure> {
    let trips = series((own, address), count, period, NUMBER)?;
    Ok((0..count)
        .filter(|number| !trips.contains_key(number))
        .collect())
}

/// [`QUICK`] datagrams, one each 20 ms: the round trips of those that came back, in microseconds.
pub fn quick(address: Ipv4Addr) -> Result<Vec<u64>, Failure> {
    quick_from(Ipv4Addr::UNSPECIFIED, address)
}

/// The same from `own`, one of this host's addresses, which chooses the way.
pub fn quick_from(own: Ipv4Addr, address: Ipv4Addr) -> Result<Vec<u64>, Failure> {
    let trips = series((own, address), QUICK.into(), QUICK_PERIOD, QUICK_OCTETS)?;
    Ok(trips
        .into_values()
        .map(|trip| u64::try_from(trip.as_micros()).unwrap_or(u64::MAX))
        .collect())
}

/// What `socket` sends is of the class `CS7`, which a radio's queues take for voice by the three bits of the precedence.
pub fn highest_class(socket: &UdpSocket) -> Result<(), Failure> {
    /// The six bits of the class above the two of ECN (RFC 2474, section 3).
    const CS7: u8 = 0b11_1000 << 2;
    rustix::net::sockopt::set_ip_tos(socket, CS7)
        .map_err(|error| io("a socket's class")(error.into()))
}

/// [`quick`] datagrams of the class `CS7`, which an access point sends by its highest user priority (RFC 8325, section 4.1, for
/// one that maps so; TID 7 by the three bits of the precedence else): how many came back.
pub fn of_the_highest_class(address: Ipv4Addr) -> Result<usize, Failure> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(io("a socket"))?;
    highest_class(&socket)?;
    let trips = series_over(&socket, address, (QUICK.into(), QUICK_PERIOD), QUICK_OCTETS)?;
    Ok(trips.len())
}

/// The octets of a datagram's number, which stands first in it.
const NUMBER: usize = size_of::<u32>();

/// `count` datagrams of `octets`, one each `period`: the round trips of those that came back while the series went, or
/// within a second of it, by their numbers.
fn series(
    (own, address): (Ipv4Addr, Ipv4Addr),
    count: u32,
    period: Duration,
    octets: usize,
) -> Result<BTreeMap<u32, Duration>, Failure> {
    let socket = UdpSocket::bind((own, 0)).map_err(io("a socket"))?;
    series_over(&socket, address, (count, period), octets)
}

fn series_over(
    socket: &UdpSocket,
    address: Ipv4Addr,
    (count, period): (u32, Duration),
    octets: usize,
) -> Result<BTreeMap<u32, Duration>, Failure> {
    socket.connect((address, ECHO)).map_err(io("a socket"))?;
    let mut went = BTreeMap::new();
    let mut trips = BTreeMap::new();
    let mut next = Instant::now();
    let mut hears = |went: &BTreeMap<u32, Instant>, until: Instant| -> Result<(), Failure> {
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            socket
                .set_read_timeout(Some(left))
                .map_err(io("a socket"))?;
            let mut heard = [0; 1_500];
            // One that does not come is counted, and no fault of the host's.
            if let Ok(length) = socket.recv(&mut heard)
                && length == octets.max(NUMBER)
                && let Some(number) = heard.first_chunk()
                && let Some((number, at)) = went.get_key_value(&u32::from_be_bytes(*number))
            {
                trips.entry(*number).or_insert_with(|| at.elapsed());
            }
        }
    };
    for number in 0..count {
        let mut sent = number.to_be_bytes().to_vec();
        sent.resize(octets.max(NUMBER), 0);
        went.insert(number, Instant::now());
        socket.send(&sent).map_err(io("a datagram"))?;
        next = next.checked_add(period).unwrap_or(next);
        hears(&went, next)?;
    }
    let last = next.checked_add(Duration::from_secs(1)).unwrap_or(next);
    hears(&went, last)?;
    Ok(trips)
}

/// Ten datagrams, one behind the other's echo or its time: how many came back whole.
pub fn datagrams(address: Ipv4Addr) -> Result<usize, Failure> {
    datagrams_from(Ipv4Addr::UNSPECIFIED, address)
}

/// The same from `own`, one of this host's addresses, which chooses the way.
pub fn datagrams_from(own: Ipv4Addr, address: Ipv4Addr) -> Result<usize, Failure> {
    let socket = UdpSocket::bind((own, 0)).map_err(io("a socket"))?;
    socket
        .set_read_timeout(Some(Duration::from_secs(1)))
        .and_then(|()| socket.connect((address, ECHO)))
        .map_err(io("a socket"))?;
    let mut came = 0_usize;
    for number in 0..10_u8 {
        let sent = [number; 1_000];
        socket.send(&sent).map_err(io("a datagram"))?;
        let mut heard = [0; 1_500];
        // One that does not come is counted, and no fault of the host's.
        if let Ok(length) = socket.recv(&mut heard)
            && heard.get(..length) == Some(&sent[..])
        {
            came = came.saturating_add(1);
        }
    }
    Ok(came)
}

/// `octets` there and back over one connection, whole, and how long that took.
pub fn stream(address: Ipv4Addr, octets: usize) -> Result<Duration, Failure> {
    stream_from(Ipv4Addr::UNSPECIFIED, address, octets)
}

/// The same from `own`, one of this host's addresses, which chooses the way.
pub fn stream_from(own: Ipv4Addr, address: Ipv4Addr, octets: usize) -> Result<Duration, Failure> {
    let begun = Instant::now();
    let mut stream = connects(own, address).map_err(io("the connection"))?;
    stream
        .set_read_timeout(Some(STEP))
        .and_then(|()| stream.set_write_timeout(Some(STEP)))
        .map_err(io("the connection"))?;
    let sent = (0..octets)
        .map(|at| u8::try_from(at % 251).unwrap_or(0))
        .collect::<Vec<_>>();
    let mut there = stream.try_clone().map_err(io("the connection"))?;
    let going = sent.clone();
    let sends = std::thread::spawn(move || there.write_all(&going));
    let mut heard = vec![0; octets];
    stream
        .read_exact(&mut heard)
        .map_err(io("the stream back"))?;
    sends
        .join()
        .map_err(|_| Failure::Defect("the sending thread panicked".to_owned()))?
        .map_err(io("the stream there"))?;
    check(heard == sent, "the stream came back changed")?;
    Ok(begun.elapsed())
}

/// A connection from `own` to the echo at `address`, within a [`STEP`].
fn connects(own: Ipv4Addr, address: Ipv4Addr) -> std::io::Result<TcpStream> {
    use rustix::net::{self, AddressFamily, SocketType, sockopt};
    let socket = net::socket(AddressFamily::INET, SocketType::STREAM, None)?;
    // A connection that is not made by then fails.
    sockopt::set_socket_timeout(&socket, sockopt::Timeout::Send, Some(STEP))?;
    net::bind(&socket, &SocketAddr::from((own, 0)))?;
    net::connect(&socket, &SocketAddr::from((address, ECHO)))?;
    Ok(TcpStream::from(socket))
}

/// A connection to the TCP echo that says something now and then.
pub struct Talk(TcpStream);

impl Talk {
    pub fn begin(address: Ipv4Addr) -> Result<Self, Failure> {
        let stream = TcpStream::connect_timeout(&SocketAddr::from((address, ECHO)), STEP)
            .map_err(io("the connection"))?;
        stream
            .set_nodelay(true)
            .and_then(|()| stream.set_read_timeout(Some(STEP)))
            .map_err(io("the connection"))?;
        Ok(Self(stream))
    }

    /// How long an echo of a few octets took.
    pub fn echoes(&mut self) -> std::io::Result<Duration> {
        let sent = Instant::now();
        self.0.write_all(&[7; 16])?;
        self.0.read_exact(&mut [0; 16])?;
        Ok(sent.elapsed())
    }
}

/// The lone echoes of [`Echoes`], one each tenth of a second.
pub const ECHOES: usize = 100;

/// Echoes of a few octets over a connection of their own, one behind the other, while something else goes. A lost one
/// comes again as TCP has it, and is late for that.
pub struct Echoes(std::thread::JoinHandle<std::io::Result<Vec<u64>>>);

impl Echoes {
    pub fn begin(address: Ipv4Addr) -> Result<Self, Failure> {
        let mut stream = TcpStream::connect_timeout(&SocketAddr::from((address, ECHO)), STEP)
            .map_err(io("the connection"))?;
        stream
            .set_nodelay(true)
            .and_then(|()| stream.set_read_timeout(Some(STEP)))
            .map_err(io("the connection"))?;
        Ok(Self(std::thread::spawn(move || {
            let mut took = Vec::new();
            let mut next = Instant::now();
            for _ in 0..ECHOES {
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
                let sent = Instant::now();
                stream.write_all(&[7; 16])?;
                stream.read_exact(&mut [0; 16])?;
                took.push(u64::try_from(sent.elapsed().as_micros()).unwrap_or(u64::MAX));
                next = next.checked_add(PERIOD).unwrap_or(next);
            }
            Ok(took)
        })))
    }

    /// The round trips of all, in microseconds.
    pub fn ended(self) -> Result<Vec<u64>, Failure> {
        self.0
            .join()
            .map_err(|_| Failure::Defect("the echoes' thread ended".to_owned()))?
            .map_err(io("an echo"))
    }
}

/// A stream as this host had it.
#[derive(Clone, Copy, Debug)]
pub struct Flowed {
    pub octets: u64,
    pub whole: Duration,
    /// How long after the first octet the first [`MEGABYTE`] was here, of one that this host read.
    pub first_megabyte: Option<Duration>,
}

/// What a short stream has, a picture or a page: how long it takes is how a stream begins.
const MEGABYTE: u64 = 1_000_000;

/// The stream that the device gives over one connection to its `port`, to its end.
pub fn read_stream((address, port): (Ipv4Addr, u16)) -> Result<Flowed, Failure> {
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from((address, port)), STEP)
        .map_err(io("the connection"))?;
    stream
        .set_read_timeout(Some(STEP))
        .map_err(io("the connection"))?;
    let (begun, mut octets, mut heard) = (Instant::now(), 0_u64, vec![0; 64 * 1_024]);
    let (mut first, mut first_megabyte) = (begun, None);
    loop {
        match stream.read(&mut heard).map_err(io("the stream"))? {
            0 => {
                return Ok(Flowed {
                    octets,
                    whole: begun.elapsed(),
                    first_megabyte,
                });
            }
            more => {
                if octets == 0 {
                    first = Instant::now();
                }
                octets = octets.saturating_add(u64::try_from(more).unwrap_or(0));
            }
        }
        if first_megabyte.is_none() && octets >= MEGABYTE {
            first_megabyte = Some(first.elapsed());
        }
    }
}

/// A stream to the device over one connection to its `port` for `whole`, as fast as it takes it, to the device's own end.
pub fn write_stream((address, port): (Ipv4Addr, u16), whole: Duration) -> Result<Flowed, Failure> {
    const PART: usize = 16 * 1_024;
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from((address, port)), STEP)
        .map_err(io("the connection"))?;
    stream
        .set_read_timeout(Some(STEP))
        .and_then(|()| stream.set_write_timeout(Some(STEP)))
        .map_err(io("the connection"))?;
    let (begun, mut octets) = (Instant::now(), 0_u64);
    while begun.elapsed() < whole {
        stream.write_all(&[0x5a; PART]).map_err(io("the stream"))?;
        octets = octets.saturating_add(PART as u64);
    }
    stream
        .shutdown(std::net::Shutdown::Write)
        .map_err(io("the stream's end"))?;
    // The device ends its own behind all of ours.
    while stream.read(&mut [0; 16]).map_err(io("the stream's end"))? != 0 {}
    Ok(Flowed {
        octets,
        whole: begun.elapsed(),
        first_megabyte: None,
    })
}

/// `offered` bits a second for `whole` over one connection, which the device sends back: the octets that went and
/// those that came back within `whole`.
pub fn paced_stream(
    address: Ipv4Addr,
    offered: u64,
    whole: Duration,
) -> Result<(u64, u64), Failure> {
    const PART: usize = 16 * 1_024;
    let stream = TcpStream::connect_timeout(&SocketAddr::from((address, ECHO)), STEP)
        .map_err(io("the connection"))?;
    stream
        .set_read_timeout(Some(STEP))
        .and_then(|()| stream.set_write_timeout(Some(STEP)))
        .map_err(io("the connection"))?;
    let mut there = stream.try_clone().map_err(io("the connection"))?;
    let begun = Instant::now();
    let sends = std::thread::spawn(move || -> std::io::Result<u64> {
        let mut went = 0_u64;
        while begun.elapsed() < whole {
            let us = u64::try_from(begun.elapsed().as_micros()).unwrap_or(u64::MAX);
            let due = us.saturating_mul(offered / 8) / 1_000_000;
            if went >= due {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            there.write_all(&[0x5a; PART])?;
            went = went.saturating_add(PART as u64);
        }
        there.shutdown(std::net::Shutdown::Write)?;
        Ok(went)
    });
    let (mut back, mut heard) = (0_u64, vec![0; PART]);
    let mut stream = stream;
    while begun.elapsed() < whole {
        let length = stream.read(&mut heard).map_err(io("the stream back"))?;
        if length == 0 {
            break;
        }
        back = back.saturating_add(u64::try_from(length).unwrap_or(0));
    }
    // The rest comes back too, or the connection would end by a reset.
    while stream.read(&mut heard).map_err(io("the stream back"))? != 0 {}
    let went = sends
        .join()
        .map_err(|_| Failure::Defect("the sending thread panicked".to_owned()))?
        .map_err(io("the stream there"))?;
    Ok((went, back))
}
