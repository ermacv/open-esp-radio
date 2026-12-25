use super::*;
use crate::engine::ACCESS_POINT;
use std::vec::Vec;

const GROUP: [u8; 6] = [0xff; 6];
const OURS: [u8; 6] = [2; 6];
const THEIRS: [u8; 6] = [4; 6];

/// The subframe of an MSDU to `destination` from `source` whose payload is `tag`, `length` times.
fn subframe(destination: [u8; 6], source: [u8; 6], (tag, length): (u8, usize)) -> Vec<u8> {
    let mut octets = [destination, source].concat();
    octets.extend(((8 + length) as u16).to_be_bytes());
    octets.extend([0xaa, 0xaa, 3, 0, 0, 0, 8, 0]);
    octets.extend(std::vec![tag; length]);
    octets
}

/// A unit of `front` octets and then these subframes, each but the last filled up to four octets.
fn unit(front: usize, subframes: &[Vec<u8>]) -> (Vec<u8>, Span) {
    let mut octets = std::vec![0x55; front];
    for (index, subframe) in subframes.iter().enumerate() {
        octets.extend(subframe);
        while index + 1 < subframes.len() && !(octets.len() - front).is_multiple_of(4) {
            octets.push(0);
        }
    }
    let span = Span::new(front, octets.len() - front).unwrap();
    (octets, span)
}

/// The MSDUs of `lent` by the first octet of the payload and its length, one asked after another.
fn read(lent: &LentData<Vec<u8>, 1>) -> Vec<(u8, usize)> {
    let mut read = Vec::new();
    let mut next = NextMsdu::FIRST;
    while let Some((msdu, behind)) = lent.msdu(next) {
        assert_eq!(msdu.ether_type, EtherType::new(0x0800));
        read.push((msdu.payload[0], msdu.payload.len()));
        next = behind;
    }
    assert!(lent.msdu(next).is_none(), "none is behind the last");
    read
}

#[test]
fn a_msdu_by_itself_is_read_once_where_it_lies() {
    let msdus = Msdus::One {
        destination: Eui48::new(OURS),
        source: Eui48::new(THEIRS),
        ether_type: EtherType::new(0x0800),
        payload: Span::new(3, 2).unwrap(),
    };
    let lent = LentData::new(ACCESS_POINT, msdus, std::vec![0, 0, 0, 7, 7, 9]);
    assert_eq!(read(&lent), [(7, 2)]);
    let msdu = lent.msdus().next().unwrap();
    assert_eq!(
        (msdu.destination, msdu.source),
        (Eui48::new(OURS), Eui48::new(THEIRS))
    );
}

/// Each MSDU of an A-MSDU is found behind the one before it, whatever its padding; one that the
/// interface sent itself, to a group, is passed wherever it lies.
#[test]
fn an_a_msdus_msdus_are_read_one_after_another() {
    let subframes = [
        subframe(GROUP, OURS, (1, 5)),
        subframe(OURS, THEIRS, (2, 6)),
        subframe(GROUP, OURS, (3, 7)),
        subframe(GROUP, THEIRS, (4, 8)),
        subframe(GROUP, OURS, (5, 9)),
    ];
    let (octets, span) = unit(34, &subframes);
    let lent = |returned, count| {
        let msdus = Msdus::Aggregate {
            subframes: span,
            count,
            returned,
        };
        LentData::<_, 1>::new(ACCESS_POINT, msdus, octets.clone())
    };
    assert_eq!(
        read(&lent(None, 5)),
        [(1, 5), (2, 6), (3, 7), (4, 8), (5, 9)]
    );
    let ours = lent(Some(Eui48::new(OURS)), 2);
    assert_eq!(read(&ours), [(2, 6), (4, 8)]);
    assert_eq!(ours.msdus().count(), 2);
}

/// What names the next MSDU of one unit names nothing safe of another; it is answered all the same.
#[test]
fn the_next_of_another_unit_ends_no_reader() {
    let (octets, span) = unit(
        26,
        &[
            subframe(OURS, THEIRS, (1, 40)),
            subframe(OURS, THEIRS, (2, 4)),
        ],
    );
    let several = Msdus::Aggregate {
        subframes: span,
        count: 2,
        returned: None,
    };
    let one = Msdus::One {
        destination: Eui48::new(OURS),
        source: Eui48::new(THEIRS),
        ether_type: EtherType::new(0x0800),
        payload: Span::new(26, 4).unwrap(),
    };
    for msdus in [several, one] {
        let lent = LentData::<_, 1>::new(ACCESS_POINT, msdus, octets.clone());
        for at in 0..=u16::MAX {
            let _ = lent.msdu(NextMsdu(at));
        }
    }
}
