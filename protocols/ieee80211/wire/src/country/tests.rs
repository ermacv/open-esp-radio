use std::vec::Vec;

use super::*;

/// The country of the tests' networks: one that allows 20 dBm on the 2.4 GHz channels 1 to 13 at 20 MHz.
pub(crate) const TEST_COUNTRY: BssCountry = {
    let mut ceilings = [None; Channel::COUNT];
    let mut slot = 0;
    while slot < 13 {
        ceilings[slot] = Some(Dbm::new(20));
        slot += 1;
    }
    BssCountry::new(*b"XY", Band::Ghz2_4, &ceilings)
};

/// The country `XY` that allows `channels`.
fn country(band: Band, channels: &[(Band, u8, ChannelWidth, i8)]) -> BssCountry {
    let mut ceilings = [None; Channel::COUNT];
    for &(band, number, width, power) in channels {
        let channel = Channel::new(band, number, width).unwrap();
        let slot = Channel::ALL.iter().position(|other| *other == channel);
        ceilings[slot.unwrap()] = Some(Dbm::new(power));
    }
    BssCountry::new(*b"XY", band, &ceilings)
}

/// Thirteen channels of one power are one group of one class; the element's length is even.
#[test]
fn channels_of_one_power_are_one_group() {
    let says = [7, 10, b'X', b'Y', 4, 201, 81, 0, 1, 13, 20, 0];
    assert_eq!(TEST_COUNTRY.as_bytes(), says);
}

/// Each class has its own groups, and a group ends where a channel is missing or has another power.
#[test]
fn a_group_ends_at_a_gap_and_at_another_power() {
    use ChannelWidth::{Mhz20, Mhz40Above, Mhz40Below};
    let ghz2_4 = |number, width, power| (Band::Ghz2_4, number, width, power);
    let says = country(
        Band::Ghz2_4,
        &[
            ghz2_4(1, Mhz20, 20),
            ghz2_4(2, Mhz20, 20),
            ghz2_4(3, Mhz20, 17),
            ghz2_4(6, Mhz20, 17),
            ghz2_4(14, Mhz20, -1),
            ghz2_4(1, Mhz40Above, 17),
            ghz2_4(2, Mhz40Above, 17),
            ghz2_4(5, Mhz40Below, 17),
            // Of another band than the network, it is not said.
            (Band::Ghz5, 36, Mhz20, 23),
        ],
    );
    #[rustfmt::skip]
    let expected = [
        7, 34, b'X', b'Y', 4,
        201, 81, 0, 1, 2, 20, 3, 1, 17, 6, 1, 17,
        201, 82, 0, 14, 1, 0xff,
        201, 83, 0, 1, 2, 17,
        201, 84, 0, 5, 1, 17,
        0,
    ];
    assert_eq!(says.as_bytes(), expected);
    let classes: Vec<_> = says.classes().map(OperatingClass::value).collect();
    assert_eq!(classes, [81, 82, 83, 84]);
}

/// At 5 GHz the channels of a group are as far apart as they are wide.
#[test]
fn a_group_of_5_ghz_steps_by_its_width() {
    use ChannelWidth::{Mhz20, Mhz40Above};
    let ghz5 = |number, width| (Band::Ghz5, number, width, 23);
    let says = country(
        Band::Ghz5,
        &[
            ghz5(36, Mhz20),
            ghz5(40, Mhz20),
            ghz5(48, Mhz20),
            ghz5(36, Mhz40Above),
            ghz5(44, Mhz40Above),
        ],
    );
    #[rustfmt::skip]
    let expected = [
        7, 18, b'X', b'Y', 4,
        201, 115, 0, 36, 2, 23, 48, 1, 23,
        201, 116, 0, 36, 2, 23,
    ];
    assert_eq!(says.as_bytes(), expected);
}

/// The most that the 2.4 GHz band can say: no channel has the power of the next one.
pub(crate) static LONGEST_OF_2_4_GHZ: BssCountry = {
    let mut ceilings = [None; Channel::COUNT];
    let mut slot = 0;
    while slot < ceilings.len() {
        ceilings[slot] = Some(Dbm::new((slot % 2) as i8));
        slot += 1;
    }
    BssCountry::new(*b"XY", Band::Ghz2_4, &ceilings)
};

/// The most that a band can say, no channel of one power with the next, fits, and every channel is in it.
#[test]
fn the_longest_element_has_its_capacity() {
    for (band, all) in [(Band::Ghz5, TRIPLETS), (Band::Ghz2_4, 4 + 32)] {
        let mut ceilings = [None; Channel::COUNT];
        // No two channels have one power.
        for (power, ceiling) in (0..).zip(&mut ceilings) {
            *ceiling = Some(Dbm::new(power));
        }
        let says = BssCountry::new(*b"XY", band, &ceilings);
        let element = says.as_bytes();
        assert_eq!(element.len(), (HEAD + 3 * all).next_multiple_of(2));
        assert_eq!(usize::from(element[1]), element.len() - 2);
        assert!(element.len() <= COUNTRY_ELEMENT_CAPACITY);
        let of_channels = element[HEAD..]
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|of| of[0] < 201);
        let expected = Channel::ALL.iter().filter(|channel| channel.band() == band);
        assert_eq!(of_channels.count(), expected.count());
    }
}
