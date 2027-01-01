//! The table of a channel: whose power each entry is, and under which ceiling.

extern crate std;

use oer_ip_espressif_wifi_mac_block::{TX_POWER_ENTRY_COUNT, TxPowerIndex};
use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};
use oer_protocols_radio_regulatory::{
    Country, FrequencySpan, Kilohertz, Mbm, MilliBel, RegulatoryDomain, Rule,
};
use std::vec::Vec;

use super::*;

/// Targets above every ceiling: an entry's primary is its place, its alternate the ceiling.
struct Named;

impl PowerTargets for Named {
    fn pair(&self, entry: TxPowerEntry, ceiling: QuarterDbm) -> TxPowerPair {
        TxPowerPair {
            primary: TxPowerIndex::new(entry.index().to_u8().cast_signed()),
            alternate: TxPowerIndex::new(ceiling.get()),
        }
    }
}

/// Channel 1 permitted at 20 dBm, channel 13 at 10.
fn permitted(number: u8) -> Permitted<RegulatedChannel> {
    const RULES: &[Rule] = &[
        Rule::new(
            FrequencySpan::new(Kilohertz::new(2_400_000), Kilohertz::new(2_430_000)).unwrap(),
            Kilohertz::new(20_000),
            Mbm::new(2000),
            oer_portable_values_bounded::Set::EMPTY,
        ),
        Rule::new(
            FrequencySpan::new(Kilohertz::new(2_430_000), Kilohertz::new(2_483_500)).unwrap(),
            Kilohertz::new(20_000),
            Mbm::new(1000),
            oer_portable_values_bounded::Set::EMPTY,
        ),
    ];
    let channel = Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap();
    RegulatoryDomain::new(Country::new(*b"XX").unwrap(), RULES)
        .unwrap()
        .permit(RegulatedChannel::from(channel))
        .unwrap()
}

const LIMITS: PowerLimits = PowerLimits {
    antenna_gain: MilliBel::new(300),
    chip_maximum: Mbm::new(2500),
    owner_cap: None,
};

/// The one ceiling that every entry was made under.
fn ceiling(powers: &ChannelPowers<Named>) -> i8 {
    let entries = TxPowerEntry::every().map(|entry| powers.table().at(entry).alternate.get());
    let [first, rest @ ..] = entries;
    assert_eq!(rest, [first; TX_POWER_ENTRY_COUNT - 1]);
    first
}

#[test]
fn an_entry_is_the_pair_of_its_place() {
    let powers = ChannelPowers::new(Named, LIMITS, permitted(1));
    let places: Vec<_> = TxPowerEntry::every()
        .map(|entry| powers.table().at(entry).primary.get())
        .into();
    assert_eq!(places, (0..26).collect::<Vec<_>>());
}

/// Each limit bounds the powers where it is the least.
#[test]
fn the_least_limit_of_a_channel_is_its_ceiling() {
    let of = |limits, channel| ceiling(&ChannelPowers::new(Named, limits, permitted(channel)));
    assert_eq!(
        of(LIMITS, 1),
        17 * 4,
        "the domain's, less the antenna's gain"
    );
    assert_eq!(of(LIMITS, 13), 7 * 4, "the other channel's");
    let chip = PowerLimits {
        chip_maximum: Mbm::new(1500),
        ..LIMITS
    };
    assert_eq!(of(chip, 1), 15 * 4);
    let owner = PowerLimits {
        owner_cap: Some(Mbm::new(1000)),
        ..chip
    };
    assert_eq!(of(owner, 1), 10 * 4);
    let mut powers = ChannelPowers::new(Named, LIMITS, permitted(1));
    powers.tuned(permitted(1), Some(QuarterDbm::new(0x30)));
    assert_eq!(ceiling(&powers), 0x30, "the PHY's cap");
    powers.tuned(permitted(13), Some(QuarterDbm::new(0x30)));
    assert_eq!(
        ceiling(&powers),
        7 * 4,
        "a cap above the ceiling changes nothing"
    );
    powers.tuned(permitted(1), None);
    assert_eq!(
        ceiling(&powers),
        17 * 4,
        "a channel leaves nothing of the last"
    );
}

/// The network's limit is of what the antenna radiates, and only lowers: it holds on each channel until the next word, and
/// a run begins without it. The radio sends at its least where the network asks for less.
#[test]
fn a_network_only_lowers_the_powers_and_never_below_the_least() {
    let most = |dbm| NetworkPower::AtMost(Dbm::new(dbm));
    let mut powers = ChannelPowers::new(Named, LIMITS, permitted(1));
    for (network, expected) in [
        (most(14), 11 * 4),
        (most(30), 17 * 4),
        (most(20), 17 * 4),
        (most(-8), -11 * 4),
        (most(-9), -11 * 4),
        (most(i8::MIN), -11 * 4),
        (NetworkPower::Unlimited, 17 * 4),
    ] {
        powers.limited(network);
        assert_eq!(ceiling(&powers), expected, "{network:?}");
    }
    powers.limited(most(12));
    powers.tuned(permitted(13), None);
    assert_eq!(ceiling(&powers), 7 * 4, "the channel's is less");
    powers.tuned(permitted(1), None);
    assert_eq!(ceiling(&powers), 9 * 4, "it holds behind a move");
    powers.started(permitted(1), None);
    assert_eq!(ceiling(&powers), 17 * 4, "the next run has none");
}
