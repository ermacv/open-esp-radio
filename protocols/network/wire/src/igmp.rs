//! IGMP: what a router asks of a network's hosts about their groups, and what they say.
//!
//! SOURCE: RFC 9776 (version 3); RFC 2236 (version 2). A parse does not check the checksum.

use oer_portable_time_values::DomainDuration;
use oer_portable_values_wire::{Error, Reader, Writer};

use crate::address::{Ipv4Address, Ipv4Group};
use crate::checksum::Checksum;

/// A message of version 2, and the first part of one of version 3.
pub const MESSAGE_LEN: usize = 8;
/// A group's record with no source. SOURCE: RFC 9776, 4.2.5.
pub const RECORD_LEN: usize = 8;
/// The least of a query of version 3. SOURCE: RFC 9776, 7.1.
const THIRD_LEN: usize = 12;

oer_portable_values_wire::bitfield! {
    /// What a message is. SOURCE: RFC 9776, 4; RFC 2236, 2.1.
    enum MessageType: u8 {
        Query = 0x11,
        Report2 = 0x16,
        Leave2 = 0x17,
        Report3 = 0x22,
    }
}

oer_portable_values_wire::bitfield! {
    /// What a record says of its group. SOURCE: RFC 9776, 4.2.13.
    pub enum RecordType: u8 {
        /// It is heard from every source but those that follow: here none follows.
        IsExclude = 2,
        /// It is heard from none any more but those that follow.
        ToInclude = 3,
        /// It is heard from now on, from every source but those that follow.
        ToExclude = 4,
    }
}

oer_portable_values_wire::bitfield! {
    /// A query's first part, and a message of version 2. SOURCE: RFC 9776, 4.1; RFC 2236, 2.
    struct Message[8] (big) {
        kind, with_kind: {u8} = 56..64;
        most, with_most: {u8} = 48..56;
        checksum, with_checksum: {u16} = 32..48;
        group, with_group: {u32} = 0..32;
    }
}

oer_portable_values_wire::bitfield! {
    /// The first part of a report. SOURCE: RFC 9776, 4.2.
    struct ReportHead[8] (big) {
        kind, with_kind: {u8} = 56..64;
        checksum, with_checksum: {u16} = 32..48;
        records, with_records: {u16} = 0..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// A record of a report. SOURCE: RFC 9776, 4.2.5.
    struct Record[8] (big) {
        kind, with_kind: {u8} = 56..64;
        /// In words of 32 bits.
        auxiliary, with_auxiliary: {u8} = 48..56;
        sources, with_sources: {u16} = 32..48;
        group, with_group: {u32} = 0..32;
    }
}

oer_portable_values_wire::bitfield! {
    /// A time's code of 128 and more. SOURCE: RFC 9776, 4.1.1.
    struct Floating[1] (little) {
        mantissa, with_mantissa: u8 = 0..4;
        exponent, with_exponent: u8 = 4..7;
        is_floating, with_is_floating: bool = 7..8;
    }
}

/// A time of a query, in tenths of a second.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Tenths(u16);

impl Tenths {
    pub const fn span<D>(self) -> DomainDuration<D> {
        DomainDuration::from_millis(self.0 as u32 * 100)
    }
}

/// Whose query it is, by its version, and for how long a host may wait with its answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Version {
    /// It says no time.
    One,
    Two(Tenths),
    Three(Tenths),
}

/// A router's question, who hears a group or what is heard at all.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Query {
    pub version: Version,
    /// `None`: every group.
    pub group: Option<Ipv4Group>,
}

impl Query {
    /// The query that `message` is; `None` for another message, which a host does not read.
    ///
    /// SOURCE: RFC 9776, 7.1, for the version, by its length and its time. Its sources are not told: whoever hears a group
    /// here hears it from everybody.
    ///
    /// # Errors
    /// [`NoQuery`]: it is none of any version.
    pub fn parse(message: &[u8]) -> Result<Option<Self>, NoQuery> {
        let mut reader = Reader::new(message);
        let head = Message::from_bytes(reader.read().map_err(|_| NoQuery)?);
        if MessageType::from_encoding(head.kind()) != MessageType::Query {
            return Ok(None);
        }
        let version = match (message.len(), head.most()) {
            (MESSAGE_LEN, 0) => Version::One,
            (MESSAGE_LEN, tenths) => Version::Two(Tenths(tenths.into())),
            (THIRD_LEN.., code) => Version::Three(floating(code)),
            _ => return Err(NoQuery),
        };
        let asked = Ipv4Address::from_bits(head.group());
        let group = Ipv4Group::new(asked);
        if group.is_none() && asked != Ipv4Address::UNSPECIFIED {
            return Err(NoQuery);
        }
        Ok(Some(Self { version, group }))
    }
}

/// A message that says it is a query, and is none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoQuery;

/// The time of `code`. SOURCE: RFC 9776, 4.1.1.
fn floating(code: u8) -> Tenths {
    let parts = Floating::from_bytes([code]);
    if !parts.is_floating() {
        return Tenths(code.into());
    }
    let mantissa = u16::from(parts.mantissa()) | 0x10;
    // Three bits and three more: ten at the most, and the five bits of the mantissa fit behind them.
    Tenths(mantissa.wrapping_shl(u32::from(parts.exponent()).wrapping_add(3)))
}

/// What a host of version 2 says of a group. SOURCE: RFC 2236, 2.1.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Said {
    Hears,
    Leaves,
}

/// A message of version 2.
pub fn second(said: Said, group: Ipv4Group) -> [u8; MESSAGE_LEN] {
    let kind = match said {
        Said::Hears => MessageType::Report2,
        Said::Leaves => MessageType::Leave2,
    };
    let message = Message::from_bytes([0; MESSAGE_LEN])
        .with_kind(kind.encoding())
        .with_group(group.address().bits());
    let sum = Checksum::new().with(&message.to_bytes()).finish();
    message.with_checksum(sum).to_bytes()
}

/// How many octets a report of `records` has.
pub const fn report_length(records: usize) -> usize {
    MESSAGE_LEN.saturating_add(records.saturating_mul(RECORD_LEN))
}

/// Write a report of version 3 of these `records`, each of a group from every source or from none, at the front of `into`.
///
/// # Errors
/// [`Error`]: there is no room for it, or there are more than a report counts.
pub fn write_report(
    into: &mut [u8],
    records: impl Iterator<Item = (RecordType, Ipv4Group)> + Clone,
) -> Result<(), Error> {
    let mut sum = Checksum::new();
    let mut count = 0_u16;
    let remaining = into.len();
    let (head, rest) = into
        .split_first_chunk_mut::<MESSAGE_LEN>()
        .ok_or(Error::Truncated {
            required: MESSAGE_LEN,
            remaining,
        })?;
    let mut writer = Writer::new(rest);
    for (kind, group) in records {
        let record = Record::from_bytes([0; RECORD_LEN])
            .with_kind(kind.encoding())
            .with_group(group.address().bits())
            .to_bytes();
        sum = sum.with(&record);
        count = count.checked_add(1).ok_or(Error::LengthOverflow)?;
        writer.write(&record)?;
    }
    let first = ReportHead::from_bytes([0; MESSAGE_LEN])
        .with_kind(MessageType::Report3.encoding())
        .with_records(count);
    let sum = sum.with(&first.to_bytes()).finish();
    *head = first.with_checksum(sum).to_bytes();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_portable_time_values::Duration;

    fn group(address: [u8; 4]) -> Ipv4Group {
        Ipv4Group::new(Ipv4Address::new(address)).unwrap()
    }

    fn query(rest: &[u8]) -> Result<Option<Query>, NoQuery> {
        Query::parse(rest)
    }

    /// RFC 9776, 7.1: the version is the length's and the time's, and no other length is a query.
    #[test]
    fn a_query_is_of_its_version() {
        let general = |version| {
            Ok(Some(Query {
                version,
                group: None,
            }))
        };
        let of = |most, length: usize| {
            let mut message = [0; 20];
            message[0] = 0x11;
            message[1] = most;
            query(&message[..length])
        };
        assert_eq!(of(0, 8), general(Version::One));
        assert_eq!(of(200, 8), general(Version::Two(Tenths(200))));
        assert_eq!(of(100, 12), general(Version::Three(Tenths(100))));
        assert_eq!(of(0, 12), general(Version::Three(Tenths(0))));
        assert_eq!(of(100, 20), general(Version::Three(Tenths(100))));
        for length in [0, 7, 9, 11] {
            assert_eq!(of(100, length), Err(NoQuery), "{length}");
        }
    }

    /// RFC 9776, 4.1.1: (mant | 0x10) << (exp + 3) from 128 on.
    #[test]
    fn a_long_time_is_a_mantissa_and_an_exponent() {
        let of = |code| {
            let Ok(Some(Query {
                version: Version::Three(most),
                ..
            })) = query(&[0x11, code, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
            else {
                panic!("a query of version 3");
            };
            most
        };
        assert_eq!(of(127), Tenths(127));
        assert_eq!(of(128), Tenths(128));
        assert_eq!(of(0x8F), Tenths(0x1F << 3));
        assert_eq!(of(0xFF), Tenths(0x1F << 10));
        let whole: Duration = of(0xFF).span();
        assert_eq!(whole, Duration::from_millis(3_174_400));
    }

    #[test]
    fn a_query_asks_for_one_group_or_for_all_and_another_message_is_none() {
        let asks = |group: [u8; 4]| {
            let mut message = [0x11, 10, 0, 0, 0, 0, 0, 0];
            message[4..].copy_from_slice(&group);
            query(&message)
        };
        assert_eq!(
            asks([239, 1, 2, 3]).unwrap().unwrap().group,
            Some(group([239, 1, 2, 3]))
        );
        assert_eq!(asks([192, 0, 2, 1]), Err(NoQuery));
        assert_eq!(query(&[0x16, 0, 0, 0, 239, 1, 2, 3]), Ok(None));
    }

    #[test]
    fn what_a_host_says_is_as_the_standards_have_it() {
        assert_eq!(
            second(Said::Hears, group([239, 1, 2, 3])),
            [0x16, 0, 0xF8, 0xFA, 239, 1, 2, 3]
        );
        assert_eq!(second(Said::Leaves, group([239, 1, 2, 3]))[0], 0x17);
        let records = [
            (RecordType::ToExclude, group([239, 1, 2, 3])),
            (RecordType::ToInclude, group([224, 0, 0, 251])),
        ];
        let mut report = [0xFF; 24];
        write_report(&mut report, records.into_iter()).unwrap();
        assert!(Checksum::new().with(&report).verifies());
        report[2..4].fill(0);
        assert_eq!(
            report,
            [
                0x22, 0, 0, 0, 0, 0, 0, 2, 4, 0, 0, 0, 239, 1, 2, 3, 3, 0, 0, 0, 224, 0, 0, 251
            ]
        );
        assert_eq!(report.len(), report_length(2));
        assert!(write_report(&mut report[..23], records.into_iter()).is_err());
    }
}
