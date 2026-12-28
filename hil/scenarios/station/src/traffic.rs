//! What goes over the link: the router's pings, and this host's datagrams and stream by the router.

use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

use oer_hil_host_harness::{Cx, Failure, Operation, check};
use oer_lab_records::router::{EchoCount, RouterOperation};

/// The echoes' port (RFC 862).
const ECHO: u16 = 7;
/// How long one step of a stream, or one datagram, may take.
const STEP: Duration = Duration::from_secs(10);
/// What a series of pings takes beside its second an echo.
const BESIDE: Duration = Duration::from_secs(30);

/// Ten pings of the router: the round trips of those that came back, in microseconds.
pub fn pings(cx: &mut Cx<'_>, name: &str, address: Ipv4Addr) -> Result<Vec<u64>, Failure> {
    echoes(cx, name, address, EchoCount::Ten)
}

/// A hundred.
pub fn series(cx: &mut Cx<'_>, name: &str, address: Ipv4Addr) -> Result<Vec<u64>, Failure> {
    echoes(cx, name, address, EchoCount::Hundred)
}

/// Whether the device answers at all.
pub fn answers(cx: &mut Cx<'_>, name: &str, address: Ipv4Addr) -> Result<(), Failure> {
    let answered = pings(cx, name, address)?;
    cx.measure(name, serde_json::json!(answered));
    check(
        answered.len() >= 9,
        format!("{} of 10 pings came back", answered.len()),
    )
}

fn echoes(
    cx: &mut Cx<'_>,
    name: &str,
    address: Ipv4Addr,
    count: EchoCount,
) -> Result<Vec<u64>, Failure> {
    let given = cx
        .operate(
            name,
            Operation::Router {
                request: RouterOperation::Ping { address, count },
            },
        )?
        .finished(BESIDE.saturating_add(Duration::from_secs(count.get().into())))?;
    let replies = given
        .result
        .get("replies")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| Failure::Incomplete("the router's echoes name no replies".to_owned()))?;
    Ok(replies
        .iter()
        .filter(|reply| reply.get("duplicate") != Some(&serde_json::Value::Bool(true)))
        .filter_map(|reply| reply.get("rtt_us")?.as_u64())
        .collect())
}

fn io(what: &str) -> impl Fn(std::io::Error) -> Failure {
    move |error| Failure::Fail(format!("{what}: {error}"))
}

/// Ten datagrams, one behind the other's echo or its time: how many came back whole.
pub fn datagrams(address: Ipv4Addr) -> Result<usize, Failure> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(io("a socket"))?;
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
    let begun = Instant::now();
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from((address, ECHO)), STEP)
        .map_err(io("the connection"))?;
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
        .map_err(|_| Failure::Incomplete("the sending thread panicked".to_owned()))?
        .map_err(io("the stream there"))?;
    check(heard == sent, "the stream came back changed")?;
    Ok(begun.elapsed())
}
