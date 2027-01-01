extern crate std;

use std::vec::Vec;

use super::*;
use crate::fuzz;
use crate::station_beacon::Among;

const TRANSMITTING: [u8; 6] = [0x8c, 0xfd, 0x0f, 0x7f, 0x1e, 0xf5];

fn bssid(octets: [u8; 6]) -> Bssid {
    Bssid::new(IndividualAddress::new(Eui48::new(octets)).unwrap()).unwrap()
}

fn size(n: u8) -> BssidSetSize {
    BssidSetSize::of_indicator(n).unwrap()
}

fn element(id: u8, body: &[u8]) -> Vec<u8> {
    [&[id, body.len() as u8], body].concat()
}

fn extension(extension: u8, body: &[u8]) -> Vec<u8> {
    element(255, &[&[extension], body].concat())
}

/// A profile of network `index`, called `ssid`, with `elements` behind the three that each has.
fn profile(index: u8, ssid: &str, elements: &[Vec<u8>]) -> Vec<u8> {
    let first = [
        element(83, &[0x11, 0x04]),
        element(0, ssid.as_bytes()),
        element(85, &[index, 3, 0]),
    ];
    [first.concat(), elements.concat()].concat()
}

/// A Multiple BSSID element of a set of 2^n with a subelement for each of `pieces`.
fn set(n: u8, pieces: &[&[u8]]) -> Vec<u8> {
    let subelements: Vec<u8> = pieces.iter().flat_map(|piece| element(0, piece)).collect();
    element(71, &[&[n], &subelements[..]].concat())
}

/// The names of the networks that `frame` tells of, each with its elements.
fn told(frame: &[u8]) -> Vec<(u8, Vec<u8>, Vec<Vec<u8>>)> {
    let Some(read) = MultipleBssid::read(frame) else {
        return Vec::new();
    };
    read.profiles(bssid(TRANSMITTING))
        .map(|profile| {
            let elements = profile.elements().map(|element| element.bytes.to_vec());
            (
                profile.set().index(),
                profile.ssid().to_vec(),
                elements.collect(),
            )
        })
        .collect()
}

const RATES: [u8; 3] = [1, 1, 0x82];
const RSN: u8 = 48;
const VENDOR: u8 = 221;

#[test]
fn a_network_s_bssid_is_the_transmitting_one_so_many_further_around() {
    for (index, last) in [(0, 0xf5), (2, 0xf7), (5, 0xf2), (7, 0xf4)] {
        let set = BssidSet::new(size(3), index, bssid(TRANSMITTING)).unwrap();
        let [.., network] = set.network().get().octets();
        assert_eq!((network, set.index()), (last, index));
        assert_eq!(set.transmitting(), bssid(TRANSMITTING));
    }
}

#[test]
fn each_index_of_each_size_is_told_back_and_none_past_it_is_one() {
    assert!(
        [0, 9, 255]
            .map(BssidSetSize::of_indicator)
            .iter()
            .all(Option::is_none)
    );
    for n in 1..=8 {
        let members = 1_u16 << n;
        for index in 0..=255 {
            let set = BssidSet::new(size(n), index, bssid(TRANSMITTING));
            assert_eq!(set.is_some(), u16::from(index) < members);
            assert!(set.is_none_or(|set| set.index() == index));
        }
    }
    // A network that the set does not reach has no place in it.
    let (own, far) = (
        bssid([0x8c, 0xfd, 0x0f, 0x7f, 0x1e, 0xf2]),
        bssid([2, 0xfd, 0x0f, 0x7f, 0x1e, 0xf2]),
    );
    let place =
        |n, network| BssidSet::of(size(n), bssid(TRANSMITTING), network).map(BssidSet::index);
    assert_eq!(
        [place(3, own), place(1, own), place(3, far)],
        [Some(5), None, None]
    );
    // The address of zeros is nobody's.
    assert_eq!(BssidSet::new(size(1), 1, bssid([0, 0, 0, 0, 0, 1])), None);
}

#[test]
fn a_network_has_its_own_elements_and_inherits_the_others() {
    let guest = profile(1, "guest", &[element(RSN, &[1])]);
    let open = profile(2, "open", &[extension(56, &[2, RSN, 244, 1, 88])]);
    let frame = [
        element(0, b"home"),
        RATES.to_vec(),
        element(RSN, &[9]),
        element(244, &[7]),
        extension(88, &[5]),
        extension(89, &[6]),
        set(2, &[&guest, &open]),
    ]
    .concat();
    let inherited = |ids: &[Vec<u8>]| ids.to_vec();
    assert_eq!(
        told(&frame),
        [
            (
                1,
                b"guest".to_vec(),
                inherited(&[
                    element(0, b"guest"),
                    element(RSN, &[1]),
                    RATES.to_vec(),
                    element(244, &[7]),
                    extension(88, &[5]),
                    extension(89, &[6]),
                ])
            ),
            (
                2,
                b"open".to_vec(),
                inherited(&[element(0, b"open"), RATES.to_vec(), extension(89, &[6])])
            ),
        ]
    );
}

#[test]
fn a_vendor_s_elements_are_the_profile_s_alone_or_all_of_the_frame_s() {
    let (wmm, other) = (
        element(VENDOR, &[0, 0x50, 0xf2, 2, 1]),
        element(VENDOR, &[0x50, 0x6f, 0x9a, 0x29]),
    );
    let without = profile(1, "a", &[]);
    let with = profile(2, "b", &[element(VENDOR, &[1, 2, 3, 4])]);
    let frame = [wmm.clone(), other.clone(), set(2, &[&without, &with])].concat();
    let vendors: Vec<Vec<Vec<u8>>> = told(&frame)
        .into_iter()
        .map(|(_, _, elements)| {
            let vendor = elements.into_iter().filter(|element| element[0] == VENDOR);
            vendor.collect()
        })
        .collect();
    assert_eq!(
        vendors,
        [
            std::vec![wmm, other],
            std::vec![element(VENDOR, &[1, 2, 3, 4])]
        ]
    );
}

#[test]
fn what_is_always_the_transmitting_network_s_is_taken_of_the_frame() {
    // Transmit Power Envelope, HT Operation and HE Operation, which no profile has to have.
    let common = [
        element(195, &[1, 40]),
        element(61, &[13]),
        extension(36, &[4]),
    ];
    let others = [
        element(195, &[1, 60]),
        element(61, &[1]),
        extension(36, &[5]),
        extension(56, &[2, 61, 195, 1, 36]),
    ];
    let frame = [common.concat(), set(1, &[&profile(1, "guest", &others)])].concat();
    let [(_, _, elements)] = &told(&frame)[..] else {
        panic!("one network");
    };
    assert_eq!(elements[0], element(0, b"guest"));
    assert_eq!(elements[1..], common);
}

#[test]
fn a_profile_that_was_cut_is_read_over_its_pieces() {
    let whole = profile(
        1,
        "guest",
        &[RATES.to_vec(), element(RSN, &[1]), element(70, &[2])],
    );
    let frame = [set(2, &[&whole]), set(2, &[&profile(2, "last", &[])])].concat();
    let expected = told(&frame);
    assert_eq!(expected.len(), 2);
    // Where an element ends: behind the index, and behind each of the three.
    let three = profile(1, "guest", &[]).len();
    for (first, second) in [(three, three + 3), (three + 3, three + 6)] {
        let (a, b, c) = (&whole[..first], &whole[first..second], &whole[second..]);
        let last = profile(2, "last", &[]);
        let cut = [set(2, &[a]), set(2, &[b]), set(2, &[c, &last])].concat();
        let names = |networks: Vec<(u8, Vec<u8>, Vec<Vec<u8>>)>| networks;
        assert_eq!(names(told(&cut)), expected);
        // The end of an element that was cut itself is left, and what stands behind it is read.
        let fragment = [&element(242, &[1, 2, 3])[..], b].concat();
        let cut = [set(2, &[a]), set(2, &[&fragment]), set(2, &[c, &last])].concat();
        assert_eq!(told(&cut), expected);
    }
}

#[test]
fn a_profile_goes_on_in_the_next_element_or_nowhere() {
    let (first, rest) = (profile(1, "guest", &[]), element(RSN, &[1]));
    let elements = |frame: Vec<u8>| {
        let [(1, _, elements)] = &told(&frame)[..] else {
            panic!("one network");
        };
        elements.len()
    };
    assert_eq!(elements([set(1, &[&first]), set(1, &[&rest])].concat()), 2);
    // Another element stands between: it is the frame's, which the network inherits.
    let between = [set(1, &[&first]), RATES.to_vec(), set(1, &[&rest])];
    assert_eq!(elements(between.concat()), 2);
    // The profile before it in its element is over.
    let two = [set(2, &[&first, &profile(2, "b", &[])]), set(2, &[&rest])].concat();
    let sizes: Vec<usize> = told(&two).iter().map(|(_, _, each)| each.len()).collect();
    assert_eq!(sizes, [1, 2]);
}

#[test]
fn a_damaged_profile_is_left_out_and_the_others_stay() {
    let good = profile(2, "good", &[]);
    let capability = element(83, &[0x11, 0x04]);
    let (ssid, index) = (element(0, b"x"), element(85, &[1, 3, 0]));
    let damaged = [
        // Not in their order, without one, and an index of zero or past the set.
        [&capability[..], &index, &ssid].concat(),
        [&capability[..], &ssid].concat(),
        profile(0, "x", &[]),
        profile(4, "x", &[]),
        // A capability of one octet, an index of none, and an element that runs past the profile.
        [&element(83, &[1])[..], &ssid, &index].concat(),
        [&capability[..], &ssid, &element(85, &[])].concat(),
        [&profile(1, "x", &[])[..], &[RSN, 9, 1]].concat(),
        // A list that runs past its element.
        profile(1, "x", &[extension(56, &[3, 1])]),
    ];
    for bad in damaged {
        let names: Vec<Vec<u8>> = told(&set(2, &[&bad, &good]))
            .into_iter()
            .map(|(_, ssid, _)| ssid)
            .collect();
        assert_eq!(names, [b"good".to_vec()], "{bad:x?}");
    }
}

#[test]
fn elements_that_say_other_sizes_are_no_set() {
    let profile = profile(1, "guest", &[]);
    assert_eq!(told(&[set(2, &[&profile]), set(2, &[])].concat()).len(), 1);
    for frame in [
        [set(2, &[&profile]), set(3, &[])].concat(),
        [set(2, &[&profile]), element(71, &[])].concat(),
        set(0, &[&profile]),
        set(9, &[&profile]),
        element(71, &[]),
    ] {
        assert!(told(&frame).is_empty());
        assert_eq!(Among::of(&frame), Among::Nobody);
    }
}

#[test]
fn a_probe_response_says_no_dtim() {
    let short = [element(83, &[0, 0]), element(0, b"a"), element(85, &[1])].concat();
    let whole = profile(2, "b", &[]);
    let frame = set(2, &[&short, &whole]);
    let dtims: Vec<Option<ProfileDtim>> = MultipleBssid::read(&frame)
        .unwrap()
        .profiles(bssid(TRANSMITTING))
        .map(|profile| profile.dtim())
        .collect();
    assert_eq!(
        dtims,
        [
            None,
            Some(ProfileDtim {
                period: 3,
                count: 0
            })
        ]
    );
}

/// The elements of a frame as one that puts them together reads them, or the frame up to its first damage.
fn split(mut octets: &[u8]) -> (Vec<Vec<u8>>, bool) {
    let mut elements = Vec::new();
    while octets.len() >= 2 && octets.len() >= 2 + usize::from(octets[1]) {
        let (element, rest) = octets.split_at(2 + usize::from(octets[1]));
        elements.push(element.to_vec());
        octets = rest;
    }
    (elements, octets.is_empty())
}

/// What [`told`] tells, each profile put together first: the reader that has the memory for it.
fn put_together(frame: &[u8]) -> Vec<(u8, Vec<u8>, Vec<Vec<u8>>)> {
    let (elements, _) = split(frame);
    let sets: Vec<&Vec<u8>> = elements.iter().filter(|element| element[0] == 71).collect();
    if sets.is_empty() || sets.iter().any(|set| set.get(2) != sets[0].get(2)) {
        return Vec::new();
    }
    if !(1..=8).contains(sets[0].get(2).unwrap_or(&0)) {
        return Vec::new();
    }
    // Each profile, whole or not, and whether the next element may go on with the last one.
    let mut profiles: Vec<(Vec<Vec<u8>>, bool)> = Vec::new();
    let mut open = false;
    for element in &elements {
        if element[0] != 71 {
            open = false;
            continue;
        }
        let (subelements, _) = split(&element[3..]);
        let pieces: Vec<&[u8]> = subelements
            .iter()
            .filter(|sub| sub[0] == 0)
            .map(|sub| &sub[2..])
            .collect();
        for (at, piece) in pieces.iter().enumerate() {
            let (mut read, whole) = split(piece);
            read.retain(|element| element[0] != 242);
            if piece.first() == Some(&83) {
                profiles.push((read, whole));
                open = true;
            } else if at == 0 && open {
                let last = profiles.last_mut().unwrap();
                last.0.extend(read);
                last.1 &= whole;
            } else {
                // Nobody's.
            }
            // One behind another in its element is a profile, or nobody's: that before it is over.
            open &= at == 0 || piece.first() == Some(&83);
        }
        open &= !pieces.is_empty();
    }
    let highest = (1_u16 << sets[0][2]) - 1;
    let network = |(own, whole): (Vec<Vec<u8>>, bool)| {
        let [capability, ssid, index, ..] = &own[..] else {
            return None;
        };
        let formed = (capability[0], ssid[0], index[0]) == (83, 0, 85)
            && capability.len() == 4
            && index.len() > 2;
        if !whole || !formed || index[2] == 0 || u16::from(index[2]) > highest {
            return None;
        }
        let key = |element: &Vec<u8>| {
            (
                element[0],
                element.get(2).filter(|_| element[0] == 255).copied(),
            )
        };
        let mut not_inherited: Vec<(u8, Option<u8>)> = own.iter().map(key).collect();
        for list in own.iter().filter(|element| key(element) == (255, Some(56))) {
            let (ids, rest) = list[3..]
                .split_first()
                .map(|(n, rest)| (usize::from(*n), rest))?;
            let (count, extensions) = rest.get(ids..)?.split_first()?;
            not_inherited.extend(rest[..ids].iter().map(|id| (*id, None)));
            let extensions = extensions.get(..usize::from(*count))?;
            not_inherited.extend(extensions.iter().map(|extension| (255, Some(*extension))));
        }
        let common = |element: &Vec<u8>| match key(element) {
            (255, Some(extension)) => [35, 36, 39, 42, 52, 55, 59].contains(&extension),
            (id, _) => {
                let ids = [
                    3, 5, 6, 7, 37, 40, 41, 42, 45, 59, 60, 61, 191, 192, 194, 195, 198,
                ];
                ids.contains(&id)
            }
        };
        let form =
            |element: &Vec<u8>| [(83, None), (85, None), (255, Some(56))].contains(&key(element));
        let said = own
            .iter()
            .filter(|element| !form(element) && !common(element));
        let inherited = elements.iter().filter(|element| {
            element[0] != 71 && (common(element) || !not_inherited.contains(&key(element)))
        });
        let elements = said.chain(inherited).cloned().collect();
        Some((index[2], ssid[2..].to_vec(), elements))
    };
    profiles.into_iter().filter_map(network).collect()
}

fn read_as_one_that_puts_together(count: usize) {
    let cut = profile(3, "third", &[RATES.to_vec(), element(RSN, &[1; 20])]);
    let frame = [
        element(0, b"home"),
        RATES.to_vec(),
        element(195, &[1, 40]),
        set(
            3,
            &[&profile(1, "a", &[extension(56, &[1, 1, 0])]), &cut[..19]],
        ),
        set(3, &[&cut[19..], &profile(2, "b", &[])]),
        element(VENDOR, &[0, 0x50, 0xf2, 2]),
    ]
    .concat();
    assert_eq!(told(&frame).len(), 3);
    let mut networks = 0;
    fuzz::inputs(&[&frame], count, 400, |input| {
        let read = told(input);
        networks += read.len();
        assert_eq!(read, put_together(input), "{input:x?}");
    });
    assert!(
        networks > count / 4,
        "the inputs tell of networks: {networks}"
    );
}

#[test]
fn profiles_are_read_where_they_lie_as_by_one_that_puts_them_together() {
    read_as_one_that_puts_together(fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn profiles_are_read_where_they_lie_in_the_full_run() {
    read_as_one_that_puts_together(fuzz::FULL);
}

/// What a network lets its stations radiate is said by its own capability and by its own Power Constraint, over the
/// Country element that is always the transmitting one's.
#[test]
fn a_network_s_power_is_its_own() {
    use crate::{network_power::NetworkPower, scan::ScanFrame, scan::ScanRecord};
    use oer_portable_values_power::Dbm;
    // The Spectrum Management bit is the first of the second octet.
    let managed = |index, elements: &[u8]| {
        let first = [
            element(83, &[1, 1]),
            element(0, b"a"),
            element(85, &[index]),
        ];
        [&first.concat()[..], elements].concat()
    };
    let constraint = |decibels| element(32, &[decibels]);
    let mut frame = std::vec![0_u8; 36];
    frame[0] = 0x80;
    frame[16..22].copy_from_slice(&TRANSMITTING);
    (frame[32], frame[35]) = (100, 1);
    frame.extend(
        [
            element(0, b"home"),
            element(3, &[13]),
            element(7, &[b'D', b'E', b' ', 1, 13, 20]),
            constraint(10),
            set(
                2,
                &[
                    // Its capability has no such bit, whatever it inherits.
                    &profile(1, "unmanaged", &[]),
                    &managed(2, &constraint(3)),
                    &managed(3, &[]),
                ],
            ),
        ]
        .concat(),
    );
    let frame = ScanFrame::parse(&frame).unwrap();
    let new = || ScanRecord::new(frame.bssid(), frame.beacon_interval());
    let mut own = new();
    frame.decode(&mut own, crate::channel::Band::Ghz2_4);
    let others = frame.profiles().map(|profile| {
        let mut record = new();
        frame.decode_profile(&profile, &mut record, crate::channel::Band::Ghz2_4);
        record.power
    });
    let at_most = |dbm| NetworkPower::AtMost(Dbm::new(dbm));
    assert_eq!(own.power, at_most(10));
    assert_eq!(
        others.collect::<Vec<_>>(),
        [NetworkPower::Unlimited, at_most(17), at_most(10)]
    );
}
