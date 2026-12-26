//! A frame's head and check, and how one is made.

use cobs::CobsEncoder;
use crc::{CRC_32_ISCSI, Crc, Digest, Table as Steps};
use oer_portable_values_bounded::bits::U8;

use crate::body::{Answer, Asked, Event, Kind, Request, RequestNumber, Sent};
use crate::message::Message;

pub(crate) const CRC32C: Crc<u32> = Crc::<u32>::new(&CRC_32_ISCSI);

/// The version of the frame, which its head says.
pub const VERSION: U8<4> = U8::constant::<1>();

oer_portable_values_wire::bitfield! {
    /// The head of a frame: `README.md`, "The frame".
    pub(crate) struct HeadField[4] (little) {
        pub(crate) kind, with_kind: (u8) = 0..4;
        pub(crate) version, with_version: (u8) = 4..8;
        pub(crate) start, with_start: {u8} = 8..16;
        pub(crate) number, with_number: {u16} = 16..32;
    }
}

oer_portable_values_wire::bitfield! {
    /// The CRC-32C of the head and the body, which ends a frame: `README.md`, "The frame".
    pub(crate) struct Check[4] (little) {
        pub(crate) crc, with_crc: {u32} = 0..32;
    }
}

/// The octets of a frame besides its body: the head before it and the check behind it.
pub(crate) const AROUND: usize = size_of::<HeadField>().saturating_add(size_of::<Check>());

/// Whose a frame is, and which of its sender's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Head {
    /// The low octet of the number of the device's start; of a host's frame, that of the start
    /// it speaks to.
    pub start: u8,
    /// One sequence for all that its sender sends in a start, whatever the kind.
    pub number: u16,
}

/// The octets that a frame with a body of `body` takes at the most, its zeros included.
pub const fn framed(body: usize) -> usize {
    cobs::max_encoding_length(body.saturating_add(AROUND)).saturating_add(2)
}

/// The place has no room for the frame, or its message does not serialize: nothing of it may be
/// sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Full;

/// The body of a frame that is being made: what is pushed goes stuffed into the place at once,
/// so a frame has no second buffer.
pub struct Octets<'p> {
    stuffed: CobsEncoder<'p>,
    crc: Digest<'static, u32, Steps<1>>,
    full: bool,
}

static STEPS: Crc<u32> = CRC32C;

impl Octets<'_> {
    /// The next octets of the body. What finds no room is told by [`write`].
    pub fn push(&mut self, octets: &[u8]) {
        self.crc.update(octets);
        self.stuff(octets);
    }

    fn stuff(&mut self, octets: &[u8]) {
        // An empty push makes the encoder forget where it stands.
        if !self.full && !octets.is_empty() {
            self.full = self.stuffed.push(octets).is_err();
        }
    }
}

/// Make the frame of `kind` and `head` in `place`, its body what `body` pushes, and give its
/// octets, the zeros around it included.
///
/// # Errors
///
/// `place` is too short ([`framed`] says how long suffices): it holds a piece of a frame.
pub fn write(
    place: &mut [u8],
    kind: Kind,
    head: Head,
    body: impl FnOnce(&mut Octets<'_>),
) -> Result<&[u8], Full> {
    let (first, rest) = place.split_first_mut().ok_or(Full)?;
    *first = 0;
    let field = HeadField::from_bytes([0; 4])
        .with_start(head.start)
        .with_number(head.number)
        .with_kind(kind.code())
        .with_version(VERSION);
    let mut octets = Octets {
        stuffed: CobsEncoder::new(rest),
        crc: STEPS.digest(),
        full: false,
    };
    octets.push(&field.to_bytes());
    body(&mut octets);
    let check = Check::from_bytes([0; 4]).with_crc(octets.crc.clone().finalize());
    octets.stuff(&check.to_bytes());
    if octets.full {
        return Err(Full);
    }
    // The octets behind the first zero, then the last one.
    let last = octets.stuffed.finalize().checked_add(1).ok_or(Full)?;
    *place.get_mut(last).ok_or(Full)? = 0;
    place.get(..last.checked_add(1).ok_or(Full)?).ok_or(Full)
}

/// The most octets of a request's or an answer's message.
pub const MAX_PAYLOAD: usize = 560;

/// The octets of the longest frame of either side: a request's, which has the most before its
/// message.
pub const PLACE: usize = framed(REQUEST_AROUND.saturating_add(MAX_PAYLOAD));

/// What stands before a request's message: the boot, its number and its key.
const REQUEST_AROUND: usize = 18;

/// A message going into the body that is being made. What finds no room is told by [`write`].
struct Payload<'o, 'p>(&'o mut Octets<'p>);

impl postcard::ser_flavors::Flavor for Payload<'_, '_> {
    type Output = ();

    fn try_extend(&mut self, octets: &[u8]) -> postcard::Result<()> {
        self.0.push(octets);
        Ok(())
    }

    fn try_push(&mut self, octet: u8) -> postcard::Result<()> {
        self.0.push(&[octet]);
        Ok(())
    }

    fn finalize(self) -> postcard::Result<()> {
        Ok(())
    }
}

/// Make the frame that answers `request` with `message`, which goes from where it lies into the
/// frame.
///
/// # Errors
///
/// The message does not fit `place`, or does not serialize.
pub fn write_answer<'p, M: Message>(
    place: &'p mut [u8],
    head: Head,
    request: RequestNumber,
    message: &M,
) -> Result<&'p [u8], Full> {
    let answer = Answer {
        request,
        payload: &[],
    };
    let mut whole = Ok(());
    let frame = write(place, Kind::Answer, head, |octets| {
        Sent::Answer(answer).put(octets);
        whole = postcard::serialize_with_flavor(message, Payload(octets));
    })?;
    whole.map_err(|_| Full).map(|()| frame)
}

/// Make the frame of an event of the stream that `request` opened: `message` goes from where it
/// lies into the frame.
///
/// # Errors
///
/// As [`write_answer`].
pub fn write_event<'p, M: Message>(
    place: &'p mut [u8],
    head: Head,
    request: RequestNumber,
    message: &M,
) -> Result<&'p [u8], Full> {
    let event = Event {
        request,
        payload: &[],
    };
    let mut whole = Ok(());
    let frame = write(place, Kind::Event, head, |octets| {
        Sent::Event(event).put(octets);
        whole = postcard::serialize_with_flavor(message, Payload(octets));
    })?;
    whole.map_err(|_| Full).map(|()| frame)
}

/// Make the frame that asks `message` of the boot `boot`.
///
/// # Errors
///
/// As [`write_answer`].
pub fn write_request<'p, M: Message>(
    place: &'p mut [u8],
    head: Head,
    boot: u64,
    request: RequestNumber,
    message: &M,
) -> Result<&'p [u8], Full> {
    let asked = Request {
        boot,
        request,
        key: M::KEY,
        payload: &[],
    };
    let mut whole = Ok(());
    let frame = write(place, Kind::Request, head, |octets| {
        Asked::Request(asked).put(octets);
        whole = postcard::serialize_with_flavor(message, Payload(octets));
    })?;
    whole.map_err(|_| Full).map(|()| frame)
}

/// Make the frame of what the device says.
///
/// # Errors
///
/// As [`write`].
pub fn write_sent<'p>(place: &'p mut [u8], head: Head, sent: &Sent<'_>) -> Result<&'p [u8], Full> {
    write(place, sent.kind(), head, |octets| sent.put(octets))
}

/// Make the frame of what the host says.
///
/// # Errors
///
/// As [`write`].
pub fn write_asked<'p>(
    place: &'p mut [u8],
    head: Head,
    asked: &Asked<'_>,
) -> Result<&'p [u8], Full> {
    write(place, asked.kind(), head, |octets| asked.put(octets))
}
