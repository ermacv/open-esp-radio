//! DNS messages: a question for the addresses of a name, and the answer to it.
//!
//! SOURCE: RFC 1035, 2.3.4 (size limits), 3.1 (name space definitions), 3.2
//! (RR definitions) and 4.1 (format of messages); RFC 6891, 6.1 (OPT record).

use oer_portable_values_bounded::Length;
use oer_portable_values_wire::{Error, Reader, Writer};

use crate::address::Ipv4Address;

pub mod multicast;

/// RFC 1035, 4.2.1: where a server hears questions.
pub const SERVER_PORT: u16 = 53;
/// RFC 1035, 4.1.1: the header.
pub const HEADER_LEN: usize = 12;
/// RFC 1035, 2.3.4: a label.
const LABEL: usize = 63;
/// RFC 1035, 2.3.4: a name in a message, a length before each label and the
/// root's behind them.
const NAME: usize = 255;
/// The labels that such a name has at most, one octet each: the name is made of them and of their lengths. A pointer stands
/// before a label or before the end, so one that leads through more of them was made to be walked for long.
const LABELS: usize = (NAME - 1) / 2;
/// The same as text, whose dots stand for all lengths but the first and the
/// root's.
pub const TEXT: usize = NAME - 2;
/// RFC 1035, 4.1.2: QTYPE and QCLASS.
const QUESTION_LEN: usize = 4;
/// RFC 6891, 6.1.2: the OPT record without an option, its root name first.
const OPT_LEN: usize = 11;
/// The longest question.
pub const LONGEST_QUESTION: usize = HEADER_LEN + NAME + QUESTION_LEN + OPT_LEN;
/// What an answer over UDP may have at most, as we ask for it: what fits a
/// packet of 1 280 octets, which every way takes, behind the headers of IPv6
/// and UDP. So it comes in one piece.
pub const LONGEST_ANSWER: u16 = 1232;

oer_portable_values_wire::bitfield! {
    /// What a response says of itself.
    /// SOURCE: RFC 1035, 4.1.1 (RCODE).
    pub enum ResponseCode: u8 {
        NoError = 0,
        FormatError = 1,
        ServerFailure = 2,
        /// NXDOMAIN: there is no such name.
        NameError = 3,
        NotImplemented = 4,
        Refused = 5,
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: RFC 1035, 4.1.1 (Header section format).
    struct Header[12] (big) {
        id, with_id: {u16} = 80..96;
        response, with_response: bool = 79..80;
        opcode, with_opcode: u8 = 75..79;
        authoritative, with_authoritative: bool = 74..75;
        truncated, with_truncated: bool = 73..74;
        recursion_desired, with_recursion_desired: bool = 72..73;
        code, with_code: u8 = 64..68;
        questions, with_questions: {u16} = 48..64;
        answers, with_answers: {u16} = 32..48;
        authorities, with_authorities: {u16} = 16..32;
        additionals, with_additionals: {u16} = 0..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// Behind a question's name.
    /// SOURCE: RFC 1035, 4.1.2 (Question section format).
    struct Asks[4] (big) {
        kind, with_kind: {u16} = 16..32;
        class, with_class: {u16} = 0..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// Behind a record's name.
    /// SOURCE: RFC 1035, 4.1.3 (Resource record format).
    struct Fields[10] (big) {
        kind, with_kind: {u16} = 64..80;
        class, with_class: {u16} = 48..64;
        life, with_life: {u32} = 16..48;
        length, with_length: {u16} = 0..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// The first octet of a label, and the first two of a pointer.
    /// SOURCE: RFC 1035, 4.1.4 (Message compression).
    struct Pointer[2] (big) {
        kind, with_kind: u8 = 14..16;
        offset, with_offset: u16 = 0..14;
    }
}

/// SOURCE: RFC 1035, 4.1.4: the kind of a label and of a pointer. The other
/// two are reserved.
const LABEL_KIND: u8 = 0;
const POINTER_KIND: u8 = 3;

/// SOURCE: RFC 1035, 3.2.2 (TYPE values) and 3.2.4 (CLASS values); RFC 6891,
/// 6.1.1 (OPT).
const A: u16 = 1;
const CNAME: u16 = 5;
const OPT: u16 = 41;
const INTERNET: u16 = 1;

/// Why a text is no name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NameRefused {
    /// Longer than 253 octets, or nothing.
    Length,
    /// A label is empty, longer than 63 octets, or begins or ends with a hyphen.
    Label,
    /// An octet that is no letter, no digit, no hyphen and no underscore.
    Octet,
    /// Its last label is a number, as an address written out has.
    Address,
}

/// A host's name, whole: nothing is put behind it to look for.
///
/// One that is known when this compiles is checked there:
///
/// ```
/// use oer_protocols_network_wire::dns::Name;
/// const SERVER: Name<'_> = match Name::new("updates.example.com") {
///     Ok(name) => name,
///     Err(_) => panic!("a name"),
/// };
/// assert!(SERVER.is("Updates.EXAMPLE.com"));
/// ```
///
/// SOURCE: RFC 1035, 2.3.1 (Preferred name syntax) and 2.3.4; RFC 1123, 2.1,
/// by which a label may begin with a digit, and the last is no number. The
/// underscore is of names that are in use all the same.
#[derive(Clone, Copy, Debug)]
pub struct Name<'a>(&'a [u8]);

impl<'a> Name<'a> {
    /// `text`, with or without the root's dot at its end.
    ///
    /// # Errors
    /// [`NameRefused`].
    pub const fn new(text: &'a str) -> Result<Self, NameRefused> {
        let mut text = text.as_bytes();
        if let [whole @ .., b'.'] = text {
            text = whole;
        }
        if text.is_empty() || text.len() > TEXT {
            return Err(NameRefused::Length);
        }
        let mut rest = text;
        // Of the label that is read: its octets, its last one, and whether all are digits.
        let (mut length, mut last, mut number) = (0_usize, b'-', true);
        while let [octet, behind @ ..] = rest {
            rest = behind;
            match *octet {
                b'.' => {
                    if length == 0 || last == b'-' {
                        return Err(NameRefused::Label);
                    }
                    (length, number) = (0, true);
                    continue;
                }
                b'-' if length == 0 => return Err(NameRefused::Label),
                b'0'..=b'9' => {}
                b'a'..=b'z' | b'A'..=b'Z' | b'-' | b'_' => number = false,
                _ => return Err(NameRefused::Octet),
            }
            last = *octet;
            length = length.saturating_add(1);
            if length > LABEL {
                return Err(NameRefused::Label);
            }
        }
        if length == 0 || last == b'-' {
            return Err(NameRefused::Label);
        }
        if number {
            return Err(NameRefused::Address);
        }
        Ok(Self(text))
    }

    /// Whether it is `other`: case says nothing (RFC 4343, 3).
    #[must_use]
    pub const fn is(&self, other: &str) -> bool {
        self.0.eq_ignore_ascii_case(other.as_bytes())
    }

    /// Whether its last label is `label`.
    #[must_use]
    pub fn ends_in(&self, label: &str) -> bool {
        self.labels()
            .last()
            .is_some_and(|last| last.eq_ignore_ascii_case(label.as_bytes()))
    }

    fn labels(&self) -> impl Iterator<Item = &'a [u8]> + use<'a> {
        self.0.split(|octet| *octet == b'.')
    }
}

/// The memory of a name, which stays where it lies.
#[derive(Debug)]
pub struct KeptName {
    octets: [u8; TEXT],
    /// Of the octets, those that are the name.
    length: Length<TEXT>,
}

impl KeptName {
    /// No name yet: it is that of no host.
    pub const NONE: Self = Self {
        octets: [0; TEXT],
        length: Length::ZERO,
    };

    /// Keep `name` in place of the one before.
    pub fn keep(&mut self, name: Name<'_>) {
        for (kept, octet) in self.octets.iter_mut().zip(name.0) {
            *kept = *octet;
        }
        self.length = Length::clamped(name.0.len());
    }

    /// The name that was kept last.
    #[must_use]
    pub fn name(&self) -> Name<'_> {
        Name(self.length.prefix(&self.octets))
    }
}

/// A question for the IPv4 addresses of a name.
#[derive(Clone, Copy, Debug)]
pub struct Question<'a> {
    /// What its answer has too: unpredictable (RFC 5452, 9.2).
    pub id: u16,
    pub name: Name<'a>,
}

impl Question<'_> {
    /// How many octets [`Self::write`] writes, [`LONGEST_QUESTION`] at most.
    #[must_use]
    pub const fn length(&self) -> Length<LONGEST_QUESTION> {
        // The first length and the root's are beside the text.
        let beside = HEADER_LEN + 2 + QUESTION_LEN + OPT_LEN;
        Length::clamped(self.name.0.len().saturating_add(beside))
    }

    /// Write it: a server is asked to look further by itself (RD), and told
    /// that it may answer with [`LONGEST_ANSWER`] octets.
    ///
    /// # Errors
    /// `writer` has no room for it.
    pub fn write(&self, writer: &mut Writer<'_>) -> Result<(), Error> {
        let header = Header::from_bytes([0; HEADER_LEN])
            .with_id(self.id)
            .with_recursion_desired(true)
            .with_questions(1)
            .with_additionals(1);
        writer.write(&header.to_bytes())?;
        for label in self.name.labels() {
            let length = Length::<LABEL>::clamped(label.len());
            writer.u8(length.to_u8())?;
            writer.write(label)?;
        }
        writer.u8(0)?;
        let asks = Asks::from_bytes([0; QUESTION_LEN])
            .with_kind(A)
            .with_class(INTERNET);
        writer.write(&asks.to_bytes())?;
        // RFC 6891, 6.1.2: the root's name, and the class is the size.
        writer.u8(0)?;
        let opt = Fields::from_bytes([0; FIELDS])
            .with_kind(OPT)
            .with_class(LONGEST_ANSWER);
        writer.write(&opt.to_bytes())
    }
}

/// RFC 1035, 4.1.3: a record's fields behind its name.
const FIELDS: usize = 10;

/// Why octets are no answer to a question.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoAnswer {
    /// They are no message, or end before it does.
    Broken,
    /// A message, and of another question, or no response.
    Another,
}

/// A response to one question.
#[derive(Clone, Copy, Debug)]
pub struct Response<'a> {
    message: &'a [u8],
    /// Where the answers begin.
    begins: usize,
    answers: u16,
    code: ResponseCode,
    truncated: bool,
}

impl<'a> Response<'a> {
    /// `message` as the answer to `question`: it has its identifier, and its
    /// name, type and class (RFC 5452, 9.1). Who sent it and where to is the
    /// caller's to compare.
    ///
    /// # Errors
    /// [`NoAnswer`].
    pub fn parse(message: &'a [u8], question: &Question<'_>) -> Result<Self, NoAnswer> {
        let mut reader = Reader::new(message);
        let header = Header::from_bytes(reader.read().map_err(|_| NoAnswer::Broken)?);
        // RFC 1035, 4.1.1: QUERY, a standard one, is 0.
        if !header.response()
            || header.opcode() != 0
            || header.id() != question.id
            || header.questions() != 1
        {
            return Err(NoAnswer::Another);
        }
        let asked = PlacedName {
            message,
            at: HEADER_LEN,
        };
        let behind = asked.ends()?;
        let mut reader = Reader::new(message.get(behind..).unwrap_or(&[]));
        let asks = Asks::from_bytes(reader.read().map_err(|_| NoAnswer::Broken)?);
        if !asked.is(question.name) || asks.kind() != A || asks.class() != INTERNET {
            return Err(NoAnswer::Another);
        }
        Ok(Self {
            message,
            begins: behind.saturating_add(QUESTION_LEN),
            answers: header.answers(),
            code: ResponseCode::from_encoding(header.code()),
            truncated: header.truncated(),
        })
    }

    #[must_use]
    pub const fn code(&self) -> ResponseCode {
        self.code
    }

    /// Whether it was cut to the size that we take: what is there is no whole
    /// set (RFC 2181, 9).
    #[must_use]
    pub const fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// Its answers, as many as its header says.
    #[must_use]
    pub const fn answers(&self) -> Answers<'a> {
        Answers {
            message: self.message,
            at: self.begins,
            left: self.answers,
        }
    }
}

/// The records of a response's answer section, in the server's order.
#[derive(Clone, Copy, Debug)]
pub struct Answers<'a> {
    message: &'a [u8],
    at: usize,
    left: u16,
}

impl<'a> Iterator for Answers<'a> {
    type Item = Result<Answer<'a>, NoAnswer>;

    /// A broken one is the last.
    fn next(&mut self) -> Option<Self::Item> {
        self.left = self.left.checked_sub(1)?;
        let record = self.record();
        if record.is_err() {
            self.left = 0;
        }
        Some(record)
    }
}

impl<'a> Answers<'a> {
    fn record(&mut self) -> Result<Answer<'a>, NoAnswer> {
        let message = self.message;
        let owner = PlacedName {
            message,
            at: self.at,
        };
        let fields_at = owner.ends()?;
        let mut reader = Reader::new(message.get(fields_at..).unwrap_or(&[]));
        let broken = |_| NoAnswer::Broken;
        let fields = Fields::from_bytes(reader.read::<FIELDS>().map_err(broken)?);
        let data_at = fields_at.saturating_add(FIELDS);
        let data = reader.take(usize::from(fields.length())).map_err(broken)?;
        self.at = data_at.saturating_add(data.len());
        let says = match (fields.class(), fields.kind()) {
            (INTERNET, A) => {
                Says::Address(Ipv4Address::read(&mut Reader::new(data)).map_err(broken)?)
            }
            (INTERNET, CNAME) => {
                let alias = PlacedName {
                    message,
                    at: data_at,
                };
                if alias.ends()? != self.at {
                    return Err(NoAnswer::Broken);
                }
                Says::Alias(alias)
            }
            _ => Says::Another,
        };
        // RFC 2181, 8: above 2^31 - 1 it is zero.
        let life = match fields.life() {
            life @ 0..=0x7FFF_FFFF => life,
            _ => 0,
        };
        Ok(Answer { owner, life, says })
    }
}

/// A record of the answer section.
#[derive(Clone, Copy, Debug)]
pub struct Answer<'a> {
    /// The name that it is of.
    pub owner: PlacedName<'a>,
    /// TTL, in seconds.
    pub life: u32,
    pub says: Says<'a>,
}

/// What a record says of its owner.
#[derive(Clone, Copy, Debug)]
pub enum Says<'a> {
    Address(Ipv4Address),
    /// CNAME: it is another name of this one, which has the addresses.
    Alias(PlacedName<'a>),
    /// Something that nobody asked.
    Another,
}

/// A name where it lies in a message. One that was given out by
/// [`Answers`] is whole.
#[derive(Clone, Copy, Debug)]
pub struct PlacedName<'a> {
    message: &'a [u8],
    at: usize,
}

/// A step of a name's walk.
enum Step<'a> {
    /// A label, and where the next one is.
    Label(&'a [u8], usize),
    /// The name goes on there: before every octet that this walk read.
    On(usize),
    /// The root: the name ends, and so many octets on is what lies behind it.
    Root,
}

impl<'a> PlacedName<'a> {
    /// What lies at `at`, in a run of labels that began at `run`.
    fn step(&self, at: usize, run: usize) -> Result<Step<'a>, NoAnswer> {
        let first = *self.message.get(at).ok_or(NoAnswer::Broken)?;
        let second = at.saturating_add(1);
        match Pointer::from_bytes([first, 0]).kind() {
            LABEL_KIND if first == 0 => Ok(Step::Root),
            LABEL_KIND => {
                let end = second.saturating_add(usize::from(first));
                let label = self.message.get(second..end).ok_or(NoAnswer::Broken)?;
                Ok(Step::Label(label, end))
            }
            POINTER_KIND => {
                let low = *self.message.get(second).ok_or(NoAnswer::Broken)?;
                let to = usize::from(Pointer::from_bytes([first, low]).offset());
                // RFC 1035, 4.1.4: to "a prior occurance", so each run begins before the one that led
                // to it, and a name has an end.
                if to >= run {
                    return Err(NoAnswer::Broken);
                }
                Ok(Step::On(to))
            }
            _ => Err(NoAnswer::Broken),
        }
    }

    /// Where the octets behind it begin, once it was read whole.
    fn ends(&self) -> Result<usize, NoAnswer> {
        let (mut at, mut run, mut behind) = (self.at, self.at, None);
        // The root's.
        let (mut length, mut pointers) = (1_usize, 0_usize);
        loop {
            match self.step(at, run)? {
                Step::Label(label, next) => {
                    length = length.saturating_add(label.len()).saturating_add(1);
                    if length > NAME {
                        return Err(NoAnswer::Broken);
                    }
                    at = next;
                }
                Step::On(to) => {
                    pointers = pointers.saturating_add(1);
                    if pointers > LABELS {
                        return Err(NoAnswer::Broken);
                    }
                    behind = behind.or(Some(at.saturating_add(2)));
                    (at, run) = (to, to);
                }
                Step::Root => return Ok(behind.unwrap_or(at.saturating_add(1))),
            }
        }
    }

    fn labels(&self) -> Labels<'a> {
        Labels {
            name: *self,
            at: self.at,
            run: self.at,
        }
    }

    /// Whether it is `name`.
    #[must_use]
    pub fn is(&self, name: Name<'_>) -> bool {
        alike(self.labels(), name.labels())
    }

    /// Whether it is the name at `other`.
    #[must_use]
    pub fn is_that(&self, other: &PlacedName<'_>) -> bool {
        alike(self.labels(), other.labels())
    }
}

/// Whether two names have the same labels: case says nothing (RFC 4343, 3).
fn alike<'a, 'b>(
    one: impl Iterator<Item = &'a [u8]>,
    mut other: impl Iterator<Item = &'b [u8]>,
) -> bool {
    for label in one {
        if !other
            .next()
            .is_some_and(|other| other.eq_ignore_ascii_case(label))
        {
            return false;
        }
    }
    other.next().is_none()
}

/// The labels of a name, which ends where it is broken.
#[derive(Clone)]
struct Labels<'a> {
    name: PlacedName<'a>,
    at: usize,
    run: usize,
}

impl<'a> Iterator for Labels<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        loop {
            match self.name.step(self.at, self.run) {
                Ok(Step::Label(label, next)) => {
                    self.at = next;
                    return Some(label);
                }
                Ok(Step::On(to)) => (self.at, self.run) = (to, to),
                Ok(Step::Root) | Err(_) => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests;
