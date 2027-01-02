use super::*;
use crate::channel::ChannelWidth;
use crate::element::Elements;

const MANAGED: CapabilityInformation =
    CapabilityInformation::from_bytes([0; 2]).with_spectrum_management(true);

fn on(number: u8, elements: &[u8]) -> Option<i8> {
    let channel = Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap();
    of(NetworkPower::said(
        MANAGED,
        Elements::new(elements),
        (Band::Ghz2_4, Some(channel)),
    ))
}

fn of(power: NetworkPower) -> Option<i8> {
    match power {
        NetworkPower::Unlimited => None,
        NetworkPower::AtMost(most) => Some(most.get()),
    }
}

/// Germany, 20 dBm on channels 1 to 13, with the octet that makes its length even.
const COUNTRY: [u8; 8] = [7, 6, b'D', b'E', b' ', 1, 13, 20];
const CONSTRAINT: [u8; 3] = [32, 1, 6];

fn both(first: &[u8], second: &[u8]) -> ([u8; 32], usize) {
    let mut all = [0; 32];
    all[..first.len()].copy_from_slice(first);
    all[first.len()..first.len() + second.len()].copy_from_slice(second);
    (all, first.len() + second.len())
}

#[test]
fn the_constraint_is_taken_from_the_countrys_maximum() {
    let (all, length) = both(&COUNTRY, &CONSTRAINT);
    assert_eq!(on(6, &all[..length]), Some(14));
    // Its order says nothing, and neither element alone more than it does.
    let (all, length) = both(&CONSTRAINT, &COUNTRY);
    assert_eq!(on(13, &all[..length]), Some(14));
    assert_eq!(on(6, &COUNTRY), Some(20));
    assert_eq!(on(6, &CONSTRAINT), None);
    assert_eq!(on(6, &[]), None);
    // A channel that the element does not have.
    assert_eq!(on(14, &all[..length]), None);
    let (all, length) = both(&COUNTRY, &[32, 1, 255]);
    assert_eq!(on(6, &all[..length]), Some(i8::MIN));
}

#[test]
fn a_network_that_does_not_manage_the_spectrum_limits_nothing() {
    let (all, length) = both(&COUNTRY, &CONSTRAINT);
    let channel = Channel::ghz2_4(6, ChannelWidth::Mhz20).ok();
    let open = CapabilityInformation::from_bytes([0; 2]);
    let said = NetworkPower::said(open, Elements::new(&all[..length]), (Band::Ghz2_4, channel));
    assert_eq!(said, NetworkPower::Unlimited);
}

/// Groups with operating classes among them: the least of those that have the channel, or of all where the frame names none.
#[test]
fn the_least_of_the_groups_with_the_channel_holds() {
    let groups = [
        7, 18, b'D', b'E', 4, 201, 81, 0, 1, 9, 20, 10, 4, 12, 201, 83, 0, 1, 9, 18, 0,
    ];
    assert_eq!(on(6, &groups), Some(18));
    assert_eq!(on(11, &groups), Some(12));
    assert_eq!(on(14, &groups), None);
    let unnamed = NetworkPower::said(MANAGED, Elements::new(&groups), (Band::Ghz2_4, None));
    assert_eq!(of(unnamed), Some(12));
    // 36 and 44, of four channels.
    let wide = [7, 6, b'D', b'E', b' ', 36, 4, 23];
    let at = |number| {
        let channel = Channel::ghz5(number, ChannelWidth::Mhz20).ok();
        of(NetworkPower::said(
            MANAGED,
            Elements::new(&wide),
            (Band::Ghz5, channel),
        ))
    };
    assert_eq!([at(36), at(48), at(52)], [Some(23), Some(23), None]);
}

/// An envelope of 20 and of 40 MHz stands in the constraint's place, and the country's maximum holds beside it.
#[test]
fn an_envelope_stands_in_the_constraints_place() {
    let of = |country: &[u8], envelope: &[u8]| {
        let (all, length) = both(country, &CONSTRAINT);
        let (all, length) = {
            let mut whole = [0; 48];
            whole[..length].copy_from_slice(&all[..length]);
            whole[length..length + envelope.len()].copy_from_slice(envelope);
            (whole, length + envelope.len())
        };
        on(6, &all[..length])
    };
    // 17 dBm for 20 MHz and 16.5 for 40.
    assert_eq!(of(&COUNTRY, &[195, 3, 1, 34, 33]), Some(16));
    assert_eq!(of(&COUNTRY, &[195, 3, 1, 60, 60]), Some(20));
    assert_eq!(of(&COUNTRY, &[195, 3, 1, 127, 127]), Some(20));
    // Of 20 MHz alone it stands beside the constraint.
    assert_eq!(of(&COUNTRY, &[195, 2, 0, 34]), Some(14));
    assert_eq!(of(&COUNTRY, &[195, 2, 0, 20]), Some(10));
    assert_eq!(of(&[], &[195, 2, 0, 0xfd]), Some(-2));
    // A regulator's for a client holds as well; a density and one cut short say nothing.
    assert_eq!(of(&COUNTRY, &[195, 2, 2 << 3, 10]), Some(5));
    assert_eq!(of(&COUNTRY, &[195, 2, 1 << 3, 10]), Some(14));
    assert_eq!(of(&COUNTRY, &[195, 2, 1, 10]), Some(14));
    // Behind one that nobody knows no other envelope is read.
    assert_eq!(of(&COUNTRY, &[195, 2, 6 << 3, 10, 195, 2, 0, 10]), Some(14));
}
