//! This computer's own resolver of multicast DNS, Avahi, by its calls on the system's D-Bus. Its command line tools ask on every
//! network that the computer is in, and these calls name one: what a case asks leaves by the laboratory's radio alone.

use std::io::{ErrorKind, Read, Write};
use std::net::Ipv4Addr;
use std::os::unix::net::UnixStream;
use std::process::Command;
use std::time::{Duration, Instant};

use oer_hil_host_harness::{Cause, Failure};

const BUS: &str = "/run/dbus/system_bus_socket";
const AVAHI: &str = "org.freedesktop.Avahi";
const SERVER: &str = "org.freedesktop.Avahi.Server";
const GROUP: &str = "org.freedesktop.Avahi.EntryGroup";
/// Longer than Avahi looks for a name, which is five seconds.
const ANSWERS_WITHIN: Duration = Duration::from_secs(15);
/// `AVAHI_PROTO_INET`.
const IPV4: i32 = 0;
/// No message of these calls is as long.
const LONGEST: usize = 1 << 16;
/// How many messages may come before the one that is waited for.
const MESSAGES: usize = 1_000;

/// An interface of this computer, by its number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Interface(i32);

impl Interface {
    /// The one that has `own`.
    ///
    /// # Errors
    /// None has it, so nobody is asked anything.
    pub fn of(own: Ipv4Addr) -> Result<Self, Failure> {
        let shown = Command::new("ip")
            .args(["-j", "-4", "address", "show"])
            .output()
            .map_err(|error| stand(&format!("ip: {error}")))?;
        interface_in(&shown.stdout, own)
            .ok_or_else(|| stand(&format!("no one interface of this computer has {own}")))
    }
}

fn stand(why: &str) -> Failure {
    Failure::NotJudged(Cause::Stand, why.to_owned())
}

/// The one interface that has `own` in what `ip` shows.
fn interface_in(shown: &[u8], own: Ipv4Addr) -> Option<Interface> {
    let shown: serde_json::Value = serde_json::from_slice(shown).ok()?;
    let own = own.to_string();
    let mut with_it = shown.as_array()?.iter().filter(|interface| {
        let addresses = interface.get("addr_info").and_then(|all| all.as_array());
        addresses.is_some_and(|all| {
            all.iter()
                .any(|one| one.get("local").and_then(|local| local.as_str()) == Some(&own))
        })
    });
    let number = with_it.next()?.get("ifindex")?.as_i64()?;
    // Nought and what is below it are Avahi's word for all of them.
    let number = i32::try_from(number).ok().filter(|number| *number > 0)?;
    with_it.next().is_none().then_some(Interface(number))
}

/// A service as Avahi found it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Service {
    pub host: String,
    pub address: String,
    pub port: u16,
}

/// A service that Avahi tells.
pub struct Told<'a> {
    pub name: &'a str,
    pub kind: &'a str,
    /// Without `.local`.
    pub host: &'a str,
    pub port: u16,
    pub texts: &'a [&'a str],
}

/// A talk with Avahi about one interface.
pub struct Avahi<S = UnixStream> {
    bus: S,
    interface: Interface,
    serial: u32,
}

impl Avahi {
    /// # Errors
    /// This computer has no such bus.
    pub fn on(interface: Interface) -> Result<Self, Failure> {
        let bus = UnixStream::connect(BUS).map_err(|error| stand(&format!("{BUS}: {error}")))?;
        bus.set_read_timeout(Some(ANSWERS_WITHIN))
            .map_err(|error| stand(&format!("{BUS}: {error}")))?;
        Self::over(bus, interface)
    }
}

impl<S: Read + Write> Avahi<S> {
    fn over(mut bus: S, interface: Interface) -> Result<Self, Failure> {
        // D-Bus Specification, "Authentication Protocol": who we are the bus sees by the socket, so the data is empty.
        bus.write_all(b"\0AUTH EXTERNAL\r\nDATA\r\n")
            .map_err(|error| lost(&error))?;
        for begins in ["DATA", "OK "] {
            let line = line(&mut bus)?;
            if !line.starts_with(begins) {
                return Err(stand("the system's bus does not let us in"));
            }
        }
        bus.write_all(b"BEGIN\r\n").map_err(|error| lost(&error))?;
        let mut talk = Self {
            bus,
            interface,
            serial: 0,
        };
        let bus = ["org.freedesktop.DBus", "/org/freedesktop/DBus"];
        talk.call(bus, "org.freedesktop.DBus", "Hello", &Arguments::default())?
            .map_err(|error| stand(&format!("the system's bus: {error}")))?;
        Ok(talk)
    }

    /// The address of `name`. `None`: nobody has it.
    ///
    /// # Errors
    /// Avahi is not there, or refused.
    pub fn address_of(&mut self, name: &str) -> Result<Option<String>, Failure> {
        let asks = self.asks().string(name).int(IPV4).word(0);
        let Some(mut found) = self.avahi("ResolveHostName", &asks)? else {
            return Ok(None);
        };
        let address = (|| {
            found.skip_words(2)?;
            found.string()?;
            found.skip_words(1)?;
            found.string()
        })();
        address.map(Some).ok_or_else(unread)
    }

    /// The names of the services of `kind` that are there.
    ///
    /// # Errors
    /// The same.
    pub fn services_of(&mut self, kind: &str) -> Result<Vec<String>, Failure> {
        let asks = self.asks().string(kind).string("local").word(0);
        if self.avahi("ServiceBrowserNew", &asks)?.is_none() {
            return Err(stand("avahi looked for no services"));
        }
        // What it found comes as signals, behind its answer, to who asked.
        let mut names = Vec::new();
        for _ in 0..MESSAGES {
            let message = self.message()?;
            if message.kind != Kind::Signal {
                continue;
            }
            match message.member.as_str() {
                "ItemNew" => {
                    let mut item = message.body();
                    let on = item.word().ok_or_else(unread)?;
                    item.skip_words(1).ok_or_else(unread)?;
                    if i32::try_from(on) == Ok(self.interface.0) {
                        names.push(item.string().ok_or_else(unread)?);
                    }
                }
                "AllForNow" => return Ok(names),
                "Failure" => return Err(stand("avahi's look for services failed")),
                _ => {}
            }
        }
        Err(unread())
    }

    /// Where the service `name` of `kind` is. `None`: nobody says it.
    ///
    /// # Errors
    /// The same.
    pub fn service(&mut self, name: &str, kind: &str) -> Result<Option<Service>, Failure> {
        let asks = self.asks().string(name).string(kind).string("local");
        let Some(mut found) = self.avahi("ResolveService", &asks.int(IPV4).word(0))? else {
            return Ok(None);
        };
        let service = (|| {
            found.skip_words(2)?;
            for _ in ["name", "kind", "domain"] {
                found.string()?;
            }
            let host = found.string()?;
            found.skip_words(1)?;
            let address = found.string()?;
            let port = found.half()?;
            Some(Service {
                host,
                address,
                port,
            })
        })();
        service.map(Some).ok_or_else(unread)
    }

    /// Tell a service on our interface, with a host of its own at `own`, for as long as this talk lasts.
    ///
    /// # Errors
    /// The same, or the name is another's.
    pub fn tells(&mut self, told: &Told<'_>, own: Ipv4Addr) -> Result<(), Failure> {
        let Some(mut made) = self.avahi("EntryGroupNew", &Arguments::default())? else {
            return Err(stand("avahi makes no group of entries"));
        };
        let group = made.string().ok_or_else(unread)?;
        let host = format!("{}.local", told.host);
        // `AVAHI_PUBLISH_NO_REVERSE`: the address has this computer's own name already.
        let address = self.asks().word(16).string(&host).string(&own.to_string());
        let service = (self.asks().word(0).string(told.name).string(told.kind))
            .string("local")
            .string(&host)
            .half(told.port)
            .octets(told.texts);
        for (member, asks) in [
            ("AddAddress", address),
            ("AddService", service),
            ("Commit", Arguments::default()),
        ] {
            self.of_group(&group, member, &asks)?;
        }
        // It asks whose the names are first, which takes it a second.
        let begun = Instant::now();
        while begun.elapsed() < ANSWERS_WITHIN {
            let mut state = self.of_group(&group, "GetState", &Arguments::default())?;
            match state.word() {
                // `AVAHI_ENTRY_GROUP_ESTABLISHED`, and what is before it.
                Some(2) => return Ok(()),
                Some(0 | 1) => std::thread::sleep(Duration::from_millis(50)),
                _ => return Err(stand("avahi's entries are another's or failed")),
            }
        }
        Err(stand("avahi does not tell its entries"))
    }

    fn of_group(&mut self, group: &str, member: &str, asks: &Arguments) -> Result<Body, Failure> {
        self.call([AVAHI, group], GROUP, member, asks)?
            .map_err(|error| stand(&format!("avahi's {member}: {error}")))
    }

    /// What each call begins with: our interface, and IPv4.
    fn asks(&self) -> Arguments {
        Arguments::default().int(self.interface.0).int(IPV4)
    }

    /// Call Avahi's server. `None`: it waited for an answer and none came.
    fn avahi(&mut self, member: &str, asks: &Arguments) -> Result<Option<Body>, Failure> {
        match self.call([AVAHI, "/"], SERVER, member, asks)? {
            Ok(body) => Ok(Some(body)),
            Err(error) if error == "org.freedesktop.Avahi.TimeoutError" => Ok(None),
            Err(error) => Err(stand(&format!("avahi's {member}: {error}"))),
        }
    }

    /// Call `member` of an object, by who has it and its path: what it returns, or its error's name.
    fn call(
        &mut self,
        [destination, path]: [&str; 2],
        interface: &str,
        member: &str,
        arguments: &Arguments,
    ) -> Result<Result<Body, String>, Failure> {
        self.serial = self.serial.wrapping_add(1).max(1);
        let message = written(
            self.serial,
            &[
                (PATH, "o", path),
                (INTERFACE, "s", interface),
                (MEMBER, "s", member),
                (DESTINATION, "s", destination),
                (SIGNATURE, "g", &arguments.signature),
            ],
            &arguments.octets,
        );
        self.bus.write_all(&message).map_err(|error| lost(&error))?;
        for _ in 0..MESSAGES {
            let message = self.message()?;
            if message.answers != Some(self.serial) {
                continue;
            }
            match message.kind {
                Kind::Returns => return Ok(Ok(message.body())),
                Kind::Error => return Ok(Err(message.error)),
                Kind::Signal | Kind::Other => {}
            }
        }
        Err(unread())
    }

    fn message(&mut self) -> Result<Message, Failure> {
        let mut head = [0; 16];
        self.bus
            .read_exact(&mut head)
            .map_err(|error| lost(&error))?;
        let (fields, body) = lengths(head).ok_or_else(unread)?;
        let whole = fields.next_multiple_of(8).saturating_add(body);
        if whole > LONGEST {
            return Err(unread());
        }
        let mut octets = head.to_vec();
        octets.resize(head.len().saturating_add(whole), 0);
        let rest = octets.get_mut(head.len()..).unwrap_or_default();
        self.bus.read_exact(rest).map_err(|error| lost(&error))?;
        Message::read(octets, fields).ok_or_else(unread)
    }
}

fn lost(error: &std::io::Error) -> Failure {
    match error.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => stand("avahi says nothing"),
        _ => stand(&format!("the system's bus: {error}")),
    }
}

fn unread() -> Failure {
    stand("the system's bus says what we do not read")
}

/// A line of the bus's greeting, without its end.
fn line(bus: &mut impl Read) -> Result<String, Failure> {
    let mut line = Vec::new();
    for _ in 0..MESSAGES {
        let mut octet = [0];
        bus.read_exact(&mut octet).map_err(|error| lost(&error))?;
        line.extend(octet);
        if line.ends_with(b"\r\n") {
            return Ok(String::from_utf8_lossy(&line).trim_end().to_owned());
        }
    }
    Err(unread())
}

// D-Bus Specification, "Message Protocol": the header's fields, by their codes.
const PATH: u8 = 1;
const INTERFACE: u8 = 2;
const MEMBER: u8 = 3;
const ERROR_NAME: u8 = 4;
const REPLY_SERIAL: u8 = 5;
const DESTINATION: u8 = 6;
const SIGNATURE: u8 = 8;

/// What a call is given, with the types of it.
#[derive(Default)]
struct Arguments {
    signature: String,
    octets: Vec<u8>,
}

impl Arguments {
    fn int(mut self, value: i32) -> Self {
        self.signature.push('i');
        aligned(&mut self.octets, 4);
        self.octets.extend(value.to_le_bytes());
        self
    }

    fn word(mut self, value: u32) -> Self {
        self.signature.push('u');
        aligned(&mut self.octets, 4);
        self.octets.extend(value.to_le_bytes());
        self
    }

    fn half(mut self, value: u16) -> Self {
        self.signature.push('q');
        aligned(&mut self.octets, 2);
        self.octets.extend(value.to_le_bytes());
        self
    }

    /// An array of arrays of octets.
    fn octets(mut self, values: &[&str]) -> Self {
        self.signature.push_str("aay");
        aligned(&mut self.octets, 4);
        let at = self.octets.len();
        self.octets.extend([0; 4]);
        for value in values {
            aligned(&mut self.octets, 4);
            self.octets.extend(length(value.len()));
            self.octets.extend(value.as_bytes());
        }
        let all = length(self.octets.len().saturating_sub(at).saturating_sub(4));
        if let Some(place) = self.octets.get_mut(at..).and_then(<[u8]>::first_chunk_mut) {
            *place = all;
        }
        self
    }

    fn string(mut self, value: &str) -> Self {
        self.signature.push('s');
        string(&mut self.octets, value);
        self
    }
}

fn aligned(octets: &mut Vec<u8>, to: usize) {
    octets.resize(octets.len().next_multiple_of(to), 0);
}

fn length(octets: usize) -> [u8; 4] {
    u32::try_from(octets).unwrap_or(u32::MAX).to_le_bytes()
}

fn string(octets: &mut Vec<u8>, value: &str) {
    aligned(octets, 4);
    octets.extend(length(value.len()));
    octets.extend(value.as_bytes());
    octets.push(0);
}

/// A call as it goes over the bus.
fn written(serial: u32, fields: &[(u8, &str, &str)], body: &[u8]) -> Vec<u8> {
    // Little-endian, a call, no flag, the first version of the protocol.
    let mut message = vec![b'l', 1, 0, 1];
    message.extend(length(body.len()));
    message.extend(serial.to_le_bytes());
    let mut all = Vec::new();
    for (code, signature, value) in fields {
        aligned(&mut all, 8);
        all.extend([*code, 1]);
        all.extend(signature.as_bytes());
        all.push(0);
        if *code == SIGNATURE {
            all.push(u8::try_from(value.len()).unwrap_or(u8::MAX));
            all.extend(value.as_bytes());
            all.push(0);
        } else {
            string(&mut all, value);
        }
    }
    message.extend(length(all.len()));
    message.extend(all);
    aligned(&mut message, 8);
    message.extend(body);
    message
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Returns,
    Error,
    Signal,
    Other,
}

/// A message of the bus's.
struct Message {
    kind: Kind,
    member: String,
    error: String,
    /// The serial of the call that it answers.
    answers: Option<u32>,
    octets: Vec<u8>,
    body: usize,
}

/// How long the fields and the body are, by a message's first sixteen octets.
fn lengths(head: [u8; 16]) -> Option<(usize, usize)> {
    let [b'l', _, _, 1, body @ .., _, _, _, _, a, b, c, d] = head else {
        return None;
    };
    let fields = u32::from_le_bytes([a, b, c, d]);
    let body = u32::from_le_bytes(body);
    Some((usize::try_from(fields).ok()?, usize::try_from(body).ok()?))
}

impl Message {
    fn read(octets: Vec<u8>, fields: usize) -> Option<Self> {
        let kind = match octets.get(1)? {
            2 => Kind::Returns,
            3 => Kind::Error,
            4 => Kind::Signal,
            _ => Kind::Other,
        };
        let (mut member, mut error, mut answers) = (String::new(), String::new(), None);
        let end = fields.checked_add(16)?;
        let mut reads = Body {
            octets: octets.get(..end)?.to_vec(),
            at: 16,
        };
        while reads.at < end {
            reads.align(8);
            let [code] = reads.take()?;
            match reads.signature()?.as_str() {
                "s" | "o" => {
                    let value = reads.string()?;
                    match code {
                        MEMBER => member = value,
                        ERROR_NAME => error = value,
                        _ => {}
                    }
                }
                "u" => {
                    let value = reads.word()?;
                    if code == REPLY_SERIAL {
                        answers = Some(value);
                    }
                }
                "g" => drop(reads.signature()?),
                _ => return None,
            }
        }
        Some(Self {
            kind,
            member,
            error,
            answers,
            octets,
            body: end.next_multiple_of(8),
        })
    }

    /// Its body begins at a multiple of eight, so each value of it lies as in a message of its own.
    fn body(self) -> Body {
        Body {
            at: self.body,
            octets: self.octets,
        }
    }
}

/// Values one behind another.
struct Body {
    octets: Vec<u8>,
    at: usize,
}

impl Body {
    const fn align(&mut self, to: usize) {
        self.at = self.at.next_multiple_of(to);
    }

    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (taken, _) = self.octets.get(self.at..)?.split_first_chunk::<N>()?;
        self.at = self.at.checked_add(N)?;
        Some(*taken)
    }

    fn word(&mut self) -> Option<u32> {
        self.align(4);
        self.take().map(u32::from_le_bytes)
    }

    fn half(&mut self) -> Option<u16> {
        self.align(2);
        self.take().map(u16::from_le_bytes)
    }

    fn skip_words(&mut self, count: usize) -> Option<()> {
        (0..count).try_for_each(|_| self.word().map(drop))
    }

    fn text(&mut self, length: usize) -> Option<String> {
        let end = self.at.checked_add(length)?;
        let text = String::from_utf8_lossy(self.octets.get(self.at..end)?).into_owned();
        // An octet of zero ends it.
        self.at = end.checked_add(1)?;
        Some(text)
    }

    fn string(&mut self) -> Option<String> {
        let length = self.word()?;
        self.text(usize::try_from(length).ok()?)
    }

    fn signature(&mut self) -> Option<String> {
        let [length] = self.take()?;
        self.text(usize::from(length))
    }
}

#[cfg(test)]
mod tests;
