//! The simulator of the kernel's radios, `mac80211_hwsim`, as the air of one of them: each frame that it sends comes here,
//! and each that it is to hear is given here. Its messages are generic netlink's.
//!
//! SOURCE: Linux v6.12, `drivers/net/wireless/virtual/mac80211_hwsim.h` (the commands, the attributes and the flags);
//! `include/uapi/linux/netlink.h` and `genetlink.h` (the headers).

use std::collections::VecDeque;
use std::os::fd::OwnedFd;
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::net::netlink::{GENERIC, SocketAddrNetlink};
use rustix::net::{AddressFamily, RecvFlags, SendFlags, SocketFlags, SocketType};

use crate::native::Word as _;

const NAME: &[u8] = b"MAC80211_HWSIM\0";

mod command {
    pub const REGISTER: u8 = 1;
    pub const FRAME: u8 = 2;
    pub const TX_INFO_FRAME: u8 = 3;
    pub const NEW_RADIO: u8 = 4;
}

mod attribute {
    pub const ADDR_RECEIVER: u16 = 1;
    pub const ADDR_TRANSMITTER: u16 = 2;
    pub const FRAME: u16 = 3;
    pub const FLAGS: u16 = 4;
    pub const RX_RATE: u16 = 5;
    pub const SIGNAL: u16 = 6;
    pub const TX_INFO: u16 = 7;
    pub const COOKIE: u16 = 8;
    pub const DESTROY_RADIO_ON_CLOSE: u16 = 16;
    pub const RADIO_NAME: u16 = 17;
    pub const FREQ: u16 = 19;
}

/// The receiver acknowledged the frame.
const TX_STAT_ACK: u32 = 1 << 2;
/// A signal that no rate fails at.
const DBM: i32 = -40;

/// The headers' lengths, and what each part of a message is filled up to.
const NETLINK: usize = 16;
const GENERIC_NETLINK: usize = 4;
const ALIGNED: usize = 4;

/// The type of an answer: an error, which nought is none.
const NLMSG_ERROR: u16 = 2;
/// The family that names the others, its one request here and the attributes of that.
const GENL_ID_CTRL: u16 = 16;
const CTRL_CMD_GETFAMILY: u8 = 3;
const CTRL_ATTR_FAMILY_ID: u16 = 1;
const CTRL_ATTR_FAMILY_NAME: u16 = 2;

/// Whether the kernel is to answer.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Answer {
    Wanted,
    None,
}

/// One message: of `family`, a `command` with these `attributes`.
fn message(
    (family, command): (u16, u8),
    (sequence, answer): (u32, Answer),
    attributes: &[(u16, &[u8])],
) -> Vec<u8> {
    const REQUEST: u16 = 1;
    const ACK: u16 = 4;
    let mut body = vec![command, 1, 0, 0];
    for (kind, value) in attributes {
        let length = u16::try_from(value.len().saturating_add(ALIGNED)).unwrap_or(u16::MAX);
        body.extend(length.octets());
        body.extend(kind.octets());
        body.extend(*value);
        body.resize(body.len().next_multiple_of(ALIGNED), 0);
    }
    let flags = match answer {
        Answer::Wanted => REQUEST | ACK,
        Answer::None => REQUEST,
    };
    let length = u32::try_from(body.len().saturating_add(NETLINK)).unwrap_or(u32::MAX);
    let mut whole = length.octets().to_vec();
    whole.extend(family.octets());
    whole.extend(flags.octets());
    whole.extend(sequence.octets());
    whole.extend([0; 4]);
    whole.extend(body);
    whole
}

/// A message that came: of which type, to which request, and what is behind its header.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Came {
    kind: u16,
    sequence: u32,
    body: Vec<u8>,
}

fn word<const N: usize>(octets: &[u8], at: usize) -> Option<[u8; N]> {
    octets.get(at..)?.first_chunk().copied()
}

/// The messages of one datagram. What is cut is left out.
fn messages(mut octets: &[u8]) -> Vec<Came> {
    let mut came = Vec::new();
    while let Some(length) = word(octets, 0).map(u32::of) {
        let Some(one) = usize::try_from(length)
            .ok()
            .filter(|length| *length >= NETLINK)
            .and_then(|length| octets.get(..length))
        else {
            break;
        };
        if let (Some(kind), Some(sequence), Some(body)) =
            (word(one, 4), word(one, 8), one.get(NETLINK..))
        {
            came.push(Came {
                kind: u16::of(kind),
                sequence: u32::of(sequence),
                body: body.to_vec(),
            });
        }
        let next = one.len().next_multiple_of(ALIGNED);
        octets = octets.get(next..).unwrap_or(&[]);
    }
    came
}

/// The value of the attribute `kind` in `octets`, which begin with one.
fn attribute(mut octets: &[u8], kind: u16) -> Option<&[u8]> {
    /// Two flags lie over the kind.
    const KIND: u16 = 0x3fff;
    loop {
        let length = usize::from(u16::of(word(octets, 0)?));
        let its = u16::of(word(octets, 2)?) & KIND;
        let value = octets.get(ALIGNED..length)?;
        if its == kind {
            return Some(value);
        }
        octets = octets.get(length.next_multiple_of(ALIGNED)..)?;
    }
}

/// A frame that a radio of the kernel's sends.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Sent {
    /// By which the simulator knows the radio. It is no address of a frame's.
    pub radio: Vec<u8>,
    flags: u32,
    tx_info: Vec<u8>,
    cookie: Vec<u8>,
    /// The channel, by its frequency in MHz.
    pub mhz: u32,
    pub frame: Vec<u8>,
}

/// The frame of a [`command::FRAME`]; `None` of another command.
fn sent(body: &[u8]) -> Option<Sent> {
    if *body.first()? != command::FRAME {
        return None;
    }
    let attributes = body.get(GENERIC_NETLINK..)?;
    let of = |kind| attribute(attributes, kind);
    Some(Sent {
        radio: of(attribute::ADDR_TRANSMITTER)?.to_vec(),
        flags: u32::of(word(of(attribute::FLAGS)?, 0)?),
        tx_info: of(attribute::TX_INFO)?.to_vec(),
        cookie: of(attribute::COOKIE)?.to_vec(),
        mhz: u32::of(word(of(attribute::FREQ)?, 0)?),
        frame: of(attribute::FRAME)?.to_vec(),
    })
}

/// The air of the kernel's radios in this network space.
pub struct Medium {
    socket: OwnedFd,
    family: u16,
    sequence: u32,
    /// The frames that came while an answer was awaited.
    came: VecDeque<Sent>,
}

/// How long the kernel may take for an answer.
const ANSWERS: Duration = Duration::from_secs(3);

impl Medium {
    /// Be the air of this space's radios, by the netlink `port`, which no other space has.
    ///
    /// # Errors
    ///
    /// The module is not there, or refuses.
    pub fn registers(port: u32) -> Result<Self, String> {
        let io = |error: rustix::io::Errno| format!("the kernel's netlink: {error}");
        let socket = rustix::net::socket_with(
            AddressFamily::NETLINK,
            SocketType::RAW,
            SocketFlags::CLOEXEC,
            Some(GENERIC),
        )
        .map_err(io)?;
        rustix::net::bind(&socket, &SocketAddrNetlink::new(port, 0)).map_err(io)?;
        let mut medium = Self {
            socket,
            family: GENL_ID_CTRL,
            sequence: 0,
            came: VecDeque::new(),
        };
        let asked = medium.asks(CTRL_CMD_GETFAMILY, &[(CTRL_ATTR_FAMILY_NAME, NAME)])?;
        let missing = "the simulator's module is not loaded; it takes root once behind each start of the computer: \
                       sudo modprobe mac80211_hwsim radios=0";
        let family = medium.answer(asked, |came| {
            let attributes = came.body.get(GENERIC_NETLINK..)?;
            let id =
                attribute(attributes, CTRL_ATTR_FAMILY_ID).filter(|_| came.kind == GENL_ID_CTRL)?;
            Some(u16::of(word(id, 0)?))
        });
        medium.family = family.map_err(|_| missing.to_owned())?;
        let asked = medium.asks(command::REGISTER, &[])?;
        medium.taken(asked, "be the air")?;
        Ok(medium)
    }

    /// Make a radio of this `name`, which no other on this computer has. It goes with this socket.
    pub fn new_radio(&mut self, name: &str) -> Result<(), String> {
        let name = [name.as_bytes(), &[0]].concat();
        let asked = self.asks(
            command::NEW_RADIO,
            &[
                (attribute::RADIO_NAME, &name),
                (attribute::DESTROY_RADIO_ON_CLOSE, &[]),
            ],
        )?;
        self.taken(asked, "make a radio")
    }

    fn asks(&mut self, command: u8, attributes: &[(u16, &[u8])]) -> Result<u32, String> {
        self.sequence = self.sequence.wrapping_add(1);
        let whole = message(
            (self.family, command),
            (self.sequence, Answer::Wanted),
            attributes,
        );
        self.sends(&whole)?;
        Ok(self.sequence)
    }

    fn sends(&self, whole: &[u8]) -> Result<(), String> {
        rustix::net::send(&self.socket, whole, SendFlags::empty())
            .map(|_| ())
            .map_err(|error| format!("the simulator: {error}"))
    }

    /// The kernel took the request `asked`.
    fn taken(&mut self, asked: u32, what: &str) -> Result<(), String> {
        // One that makes a radio answers with its number.
        self.answer(asked, |came| (came.kind == NLMSG_ERROR).then_some(()))
            .map_err(|error| format!("to {what}: {error}"))
    }

    fn answer<A>(&mut self, asked: u32, is: impl Fn(&Came) -> Option<A>) -> Result<A, String> {
        let begun = std::time::Instant::now();
        while begun.elapsed() < ANSWERS {
            for came in self.reads(Duration::from_millis(100))? {
                let error = word(&came.body, 0).map(i32::of);
                if came.kind == NLMSG_ERROR && came.sequence == asked && error < Some(0) {
                    let error = error.unwrap_or(0).saturating_abs();
                    return Err(std::io::Error::from_raw_os_error(error).to_string());
                }
                if came.sequence == asked
                    && let Some(answer) = is(&came)
                {
                    return Ok(answer);
                }
                self.came.extend(sent(&came.body));
            }
        }
        Err("no answer".to_owned())
    }

    /// What comes within `wait`.
    fn reads(&mut self, wait: Duration) -> Result<Vec<Came>, String> {
        let io = |error: rustix::io::Errno| format!("the simulator: {error}");
        let timeout = Timespec::try_from(wait).map_err(|error| error.to_string())?;
        let mut polled = [PollFd::new(&self.socket, PollFlags::IN)];
        if poll(&mut polled, Some(&timeout)).map_err(io)? == 0 {
            return Ok(Vec::new());
        }
        let mut octets = vec![0; 1 << 16];
        let (length, _) =
            rustix::net::recv(&self.socket, &mut octets[..], RecvFlags::empty()).map_err(io)?;
        Ok(messages(octets.get(..length).unwrap_or(&[])))
    }

    /// The frames that the radios send within `wait`, or none.
    pub fn takes(&mut self, wait: Duration) -> Result<Vec<Sent>, String> {
        let wait = if self.came.is_empty() {
            wait
        } else {
            Duration::ZERO
        };
        let read = self.reads(wait)?;
        self.came
            .extend(read.iter().filter_map(|came| sent(&came.body)));
        Ok(self.came.drain(..).collect())
    }

    /// Tell the radio what became of its frame.
    pub fn went(&mut self, sent: &Sent, acknowledged: bool) -> Result<(), String> {
        let flags = sent.flags | if acknowledged { TX_STAT_ACK } else { 0 };
        self.gives(
            command::TX_INFO_FRAME,
            &[
                (attribute::ADDR_TRANSMITTER, &sent.radio),
                (attribute::FLAGS, &flags.octets()),
                (attribute::SIGNAL, &DBM.octets()),
                (attribute::TX_INFO, &sent.tx_info),
                (attribute::COOKIE, &sent.cookie),
            ],
        )
    }

    /// The `radio` hears `frame` on the channel of `mhz`.
    pub fn hears(&mut self, radio: &[u8], mhz: u32, frame: &[u8]) -> Result<(), String> {
        self.gives(
            command::FRAME,
            &[
                (attribute::ADDR_RECEIVER, radio),
                (attribute::FRAME, frame),
                (attribute::RX_RATE, &0_u32.octets()),
                (attribute::SIGNAL, &DBM.octets()),
                (attribute::FREQ, &mhz.octets()),
            ],
        )
    }

    fn gives(&mut self, command: u8, attributes: &[(u16, &[u8])]) -> Result<(), String> {
        self.sequence = self.sequence.wrapping_add(1);
        let whole = message(
            (self.family, command),
            (self.sequence, Answer::None),
            attributes,
        );
        self.sends(&whole)
    }
}

/// By which the simulator knows a radio, of its interface's address.
pub fn radio_of(address: [u8; 6]) -> Vec<u8> {
    // SOURCE: Linux v6.12, `mac80211_hwsim.c`, `mac80211_hwsim_new_radio`: the second address of a radio, with this bit.
    let [first, rest @ ..] = address;
    [&[first | 0x40][..], &rest].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame of a radio's comes out of a datagram of two messages as it was written, whatever its length.
    #[test]
    fn a_frame_is_read_as_it_was_written() {
        for length in 24..30 {
            let frame: Vec<u8> = (0..length).collect();
            let written = Sent {
                radio: vec![0x42, 0, 0, 0, 1, 0],
                flags: 1,
                tx_info: vec![1, 2, 3],
                cookie: vec![9; 8],
                mhz: 2_437,
                frame,
            };
            let first = message((7, command::NEW_RADIO), (1, Answer::Wanted), &[]);
            let second = message(
                (7, command::FRAME),
                (2, Answer::None),
                &[
                    (attribute::ADDR_TRANSMITTER, &written.radio),
                    (attribute::FRAME, &written.frame),
                    (attribute::FLAGS, &written.flags.octets()),
                    (attribute::TX_INFO, &written.tx_info),
                    (attribute::COOKIE, &written.cookie),
                    (attribute::FREQ, &written.mhz.octets()),
                ],
            );
            let came = messages(&[first, second.clone()].concat());
            assert_eq!(came.len(), 2);
            assert_eq!((came[0].sequence, sent(&came[0].body)), (1, None));
            assert_eq!(sent(&came[1].body), Some(written));
            // One that is cut is none.
            assert!(messages(&second[..second.len() - 1]).is_empty());
        }
    }
}
