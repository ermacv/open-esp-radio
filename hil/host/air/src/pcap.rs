//! The classic pcap file, as `tcpdump -w` writes it.
//!
//! SOURCE: the manual page `pcap-savefile(5)` of libpcap: a header of 24 octets, whose magic
//! says the byte order and the unit of a time's fraction, then each record with 16 of its own.

use std::time::Duration;

use oer_portable_values_wire::Reader;

/// The link type of 802.11 frames behind a radiotap header.
///
/// SOURCE: `LINKTYPE_IEEE802_11_RADIOTAP` of the tcpdump group's list of link types.
const RADIOTAP: u32 = 127;

/// Why a file is no whole capture of 802.11 frames with radiotap headers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// It does not begin as a pcap file.
    NoPcap,
    /// Its frames are of this link type.
    LinkType(u32),
    /// It ends inside record `record`, counted from zero.
    Cut { record: u64 },
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoPcap => write!(formatter, "the file is no pcap file"),
            Self::LinkType(found) => write!(
                formatter,
                "the file holds link type {found}, not {RADIOTAP}, 802.11 with radiotap"
            ),
            Self::Cut { record } => write!(formatter, "the file ends inside record {record}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// A captured frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Record<'a> {
    /// When, since the epoch of the listener's clock.
    pub at: Duration,
    /// The octets kept.
    pub octets: &'a [u8],
    /// The octets that it had on the air, its radiotap header among them.
    pub length: u32,
}

/// The unit of a time's fraction.
#[derive(Clone, Copy, Debug)]
enum Fraction {
    Micros,
    Nanos,
}

/// The records of a file, in its order.
#[derive(Clone, Debug)]
pub struct Records<'a> {
    rest: Reader<'a>,
    word: fn([u8; 4]) -> u32,
    fraction: Fraction,
    record: u64,
}

impl<'a> Records<'a> {
    /// The records of the file `octets`.
    ///
    /// # Errors
    /// It is no pcap file, or one of another link type.
    pub fn new(octets: &'a [u8]) -> Result<Self, Refusal> {
        let mut rest = Reader::new(octets);
        let magic = rest.read::<4>().map_err(|_| Refusal::NoPcap)?;
        let (word, fraction): (fn([u8; 4]) -> u32, _) = match magic {
            [0xd4, 0xc3, 0xb2, 0xa1] => (u32::from_le_bytes, Fraction::Micros),
            [0x4d, 0x3c, 0xb2, 0xa1] => (u32::from_le_bytes, Fraction::Nanos),
            [0xa1, 0xb2, 0xc3, 0xd4] => (u32::from_be_bytes, Fraction::Micros),
            [0xa1, 0xb2, 0x3c, 0x4d] => (u32::from_be_bytes, Fraction::Nanos),
            _ => return Err(Refusal::NoPcap),
        };
        // The version, two words that are zero, and the octets kept at most.
        rest.take(16).map_err(|_| Refusal::NoPcap)?;
        // The four highest bits may say how long the frames' FCS is.
        let link = word(rest.read().map_err(|_| Refusal::NoPcap)?) & 0x0fff_ffff;
        if link != RADIOTAP {
            return Err(Refusal::LinkType(link));
        }
        Ok(Self {
            rest,
            word,
            fraction,
            record: 0,
        })
    }

    fn read(&mut self) -> Result<Record<'a>, oer_portable_values_wire::Error> {
        let mut word = || self.rest.read().map(self.word);
        let (seconds, fraction, kept, length) = (word()?, word()?, word()?, word()?);
        let fraction = match self.fraction {
            Fraction::Micros => Duration::from_micros(fraction.into()),
            Fraction::Nanos => Duration::from_nanos(fraction.into()),
        };
        Ok(Record {
            at: Duration::from_secs(seconds.into()).saturating_add(fraction),
            octets: self.rest.take(kept as usize)?,
            length,
        })
    }
}

impl<'a> Iterator for Records<'a> {
    type Item = Result<Record<'a>, Refusal>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        let record = self.record;
        self.record = record.saturating_add(1);
        Some(self.read().map_err(|_| {
            // Nothing after it can be found.
            self.rest = Reader::new(&[]);
            Refusal::Cut { record }
        }))
    }
}
