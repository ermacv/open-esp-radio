//! A device that is found by its name (RFC 6762 and 6763): asked by this host as one who knows nothing of multicast DNS asks,
//! and by this computer's own resolver, which is another's work. Both ask by the laboratory's radio alone.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use oer_hil_host_harness::{Cx, Failure, check};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dns::multicast::{
    Answer, Data, Label, Letter, LocalName, Message, PORT, Purpose, Readers, Record, Sought,
};
use serde_json::json;

use crate::avahi::{Avahi, Interface, Service, Told};
use crate::link::io;

/// The names that the images have (`hil/echo`, `place.rs`).
pub const HOST: &str = "oer-echo";
const KIND: &str = "_oer-echo._udp";
const SERVICE: &str = "An echo";
/// The port of an echo (RFC 862).
const ECHO: u16 = 7;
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

/// The service that this computer tells, for a device to find.
pub const DESK: Told<'static> = Told {
    name: "An echo's desk",
    kind: KIND,
    host: "oer-desk",
    port: 4242,
    texts: &["a=1", "another text"],
};

/// Have this computer's resolver tell [`DESK`] on the network where it has `own`, until the talk with it is let go.
///
/// # Errors
/// It does not.
pub fn a_desk(own: Ipv4Addr) -> Result<Avahi, Failure> {
    let mut avahi = Avahi::on(Interface::of(own)?)?;
    avahi.tells(&DESK, own)?;
    Ok(avahi)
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
    by_this_computer(own, (HOST, SERVICE), device)?;
    cx.measure("this-computer-s-resolver", json!("finds both"));
    Ok(())
}

/// This computer's resolver finds the host and its service, by the names that `device` has, in the network where it is `own`.
///
/// # Errors
/// It does not.
pub fn by_this_computer(
    own: Ipv4Addr,
    (host, service): (&str, &str),
    device: Ipv4Addr,
) -> Result<(), Failure> {
    let mut avahi = Avahi::on(Interface::of(own)?)?;
    let host = format!("{host}.local");
    let address = device.to_string();
    let found = avahi.address_of(&host)?;
    check(
        found.as_ref() == Some(&address),
        format!("this computer's resolver does not find {host}"),
    )?;
    let there = avahi.services_of(KIND)?;
    let at = Service {
        host,
        address,
        port: ECHO,
    };
    check(
        there.iter().any(|name| name == service) && avahi.service(service, KIND)? == Some(at),
        format!("this computer's resolver does not find {service}"),
    )
}

/// This computer's resolver finds the name no more: what it had of it was taken back.
///
/// # Errors
/// It does.
pub fn is_gone(cx: &mut Cx<'_>, own: Ipv4Addr) -> Result<(), Failure> {
    // RFC 6762, 10.1: what is taken back is forgotten a second later.
    std::thread::sleep(Duration::from_secs(2));
    let found = Avahi::on(Interface::of(own)?)?.address_of(&format!("{HOST}.local"))?;
    let gone = found.is_none();
    cx.measure("this-computer-s-resolver-after-it", json!({ "gone": gone }));
    check(gone, "this computer's resolver has the name yet".to_owned())
}
