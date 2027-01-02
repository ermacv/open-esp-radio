//! A device that is found by its name (RFC 6762 and 6763): asked by this host as one who knows nothing of multicast DNS asks,
//! and by this computer's own resolver, which is another's work.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::process::Command;
use std::time::{Duration, Instant};

use oer_hil_host_harness::{Cause, Cx, Failure, check};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dns::multicast::{
    Answer, Data, Label, Letter, LocalName, Message, PORT, Purpose, Readers, Record, Sought,
};
use serde_json::json;

use crate::link::io;

/// The names that the images have (`hil/echo`, `place.rs`).
pub const HOST: &str = "oer-echo";
const KIND: &str = "_oer-echo._udp";
const SERVICE: &str = "An echo";
/// How often the name is asked for.
const TIMES: u32 = 20;
const ANSWERS_WITHIN: Duration = Duration::from_secs(1);

/// Ask for the address of `host` from `own`: how long the answer took, which says `device`. `None`: none came in a second.
///
/// # Errors
/// A socket refused, or the answer is another than `device`.
pub fn asked(own: Ipv4Addr, host: &str, device: Ipv4Addr) -> Result<Option<Duration>, Failure> {
    let label =
        Label::new(host.as_bytes()).ok_or_else(|| Failure::Defect(format!("{host} is no name")))?;
    let name = LocalName::Host(label);
    let socket = UdpSocket::bind((own, 0)).map_err(io("a socket"))?;
    let mut question = [0; 512];
    let full = |_| Failure::Defect("a question without room".to_owned());
    let mut letter = Letter::begin(&mut question, Readers::Hosts).map_err(full)?;
    letter.ask(name, Answer::ToAll).map_err(full)?;
    let length = letter.finish(Purpose::Asks);
    let question = question.get(..length).unwrap_or(&[]);
    let begun = Instant::now();
    socket
        .send_to(question, (Ipv4Addr::new(224, 0, 0, 251), PORT))
        .map_err(io("a question to the group"))?;
    let ours = Record {
        name,
        data: Data::Address(Ipv4Address::new(device.octets())),
    };
    let mut text = [0; 1500];
    loop {
        let left = ANSWERS_WITHIN.saturating_sub(begun.elapsed());
        if left.is_zero() {
            return Ok(None);
        }
        socket
            .set_read_timeout(Some(left))
            .map_err(io("a socket"))?;
        // This computer's own resolver may say that it has no such name; the device alone is heard.
        let Ok((length, SocketAddr::V4(from))) = socket.recv_from(&mut text) else {
            return Ok(None);
        };
        if *from.ip() != device {
            continue;
        }
        let read = text
            .get(..length)
            .and_then(|text| Message::parse(text).ok());
        let says = read.is_some_and(|read| {
            read.records()
                .any(|told| told.is_of(&Sought::of(name)) && told.says(&ours))
        });
        check(
            says,
            "the device's answer does not say its address".to_owned(),
        )?;
        return Ok(Some(begun.elapsed()));
    }
}

/// What a tool of Avahi's prints, which ends by itself.
fn avahi(tool: &str, arguments: &[&str]) -> Result<String, Failure> {
    let done = Command::new(tool)
        .args(arguments)
        .output()
        .map_err(|error| {
            Failure::NotJudged(Cause::Stand, format!("{tool} of this computer: {error}"))
        })?;
    Ok(String::from_utf8_lossy(&done.stdout).into_owned())
}

/// Ask for the name many times, and have this computer's resolver find the host and its service.
///
/// # Errors
/// Nobody answers, or this computer finds nothing or something else.
pub fn by_its_name(cx: &mut Cx<'_>, own: Ipv4Addr, device: Ipv4Addr) -> Result<(), Failure> {
    let begun = Instant::now();
    // It asks for its name for a second before it is its own.
    while asked(own, HOST, device)?.is_none() {
        check(
            begun.elapsed() < Duration::from_secs(20),
            "nobody answers for the device's name".to_owned(),
        )?;
    }
    let mut took = Vec::new();
    for _ in 0..TIMES {
        took.extend(asked(own, HOST, device)?.map(|took| took.as_micros()));
    }
    took.sort_unstable();
    cx.measure("asked-as-of-a-server-us", json!(took));
    // The group's own frames are not acknowledged, and the question is one.
    check(
        took.len() >= 18,
        format!("{} of {TIMES} questions were answered", took.len()),
    )?;
    let found = avahi("avahi-resolve", &["-4", "-n", &format!("{HOST}.local")])?;
    let found_it = found.split_whitespace().last() == Some(&device.to_string());
    let listed = avahi("avahi-browse", &["-r", "-t", "-p", KIND])?;
    // A line of what was resolved: its name with the octets of a space written out, then the host, its address and its port.
    let service = SERVICE.replace(' ', "\\032");
    let listed_it = listed.lines().any(|line| {
        let parts: Vec<_> = line.split(';').collect();
        line.starts_with('=')
            && parts.get(3) == Some(&service.as_str())
            && parts.get(6) == Some(&format!("{HOST}.local").as_str())
            && parts.get(7) == Some(&device.to_string().as_str())
            && parts.get(8) == Some(&"7")
    });
    cx.measure(
        "this-computer-s-resolver",
        json!({ "name": found_it, "service": listed_it }),
    );
    check(
        found_it,
        "this computer's resolver does not find the name".to_owned(),
    )?;
    check(
        listed_it,
        "this computer's resolver does not list the echo".to_owned(),
    )
}

/// This computer's resolver finds the name no more: what it had of it was taken back.
///
/// # Errors
/// It does.
pub fn is_gone(cx: &mut Cx<'_>) -> Result<(), Failure> {
    // RFC 6762, 10.1: what is taken back is forgotten a second later.
    std::thread::sleep(Duration::from_secs(2));
    let found = avahi("avahi-resolve", &["-4", "-n", &format!("{HOST}.local")])?;
    let gone = found.split_whitespace().next().is_none();
    cx.measure("this-computer-s-resolver-after-it", json!({ "gone": gone }));
    check(gone, "this computer's resolver has the name yet".to_owned())
}
