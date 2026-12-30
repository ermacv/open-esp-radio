use super::*;

#[derive(Clone, Copy, Debug)]
struct Span(u32, u32);

impl RadioChannel for Span {
    fn span(&self) -> FrequencySpan {
        FrequencySpan::new(Kilohertz::new(self.0), Kilohertz::new(self.1)).unwrap()
    }
}

const RULES: &[Rule] = &[
    Rule::new(
        FrequencySpan::new(Kilohertz::new(2_400_000), Kilohertz::new(2_483_500)).unwrap(),
        Kilohertz::new(40_000),
        Mbm::new(2000),
        Set::EMPTY,
    ),
    Rule::new(
        FrequencySpan::new(Kilohertz::new(5_150_000), Kilohertz::new(5_250_000)).unwrap(),
        Kilohertz::new(80_000),
        Mbm::new(2300),
        RuleFlag::NoIr.set(),
    ),
    Rule::new(
        FrequencySpan::new(Kilohertz::new(5_250_000), Kilohertz::new(5_350_000)).unwrap(),
        Kilohertz::new(80_000),
        Mbm::new(2000),
        RuleFlag::Dfs.set(),
    ),
];

fn domain() -> RegulatoryDomain {
    RegulatoryDomain::new(Country::new(*b"XX").unwrap(), RULES).unwrap()
}

const NO_LIMITS: PowerLimits = PowerLimits {
    antenna_gain: MilliBel::new(0),
    chip_maximum: Mbm::new(i32::MAX),
    owner_cap: None,
};

#[test]
fn country_is_two_uppercase_letters() {
    assert!(Country::new(*b"DE").is_ok());
    assert!(Country::new(*b"de").is_err());
    assert!(Country::new(*b"D1").is_err());
}

#[test]
fn domain_rejects_unsorted_and_overlapping_rules() {
    static OVERLAP: [Rule; 2] = [
        Rule::new(
            FrequencySpan::new(Kilohertz::new(2_400_000), Kilohertz::new(2_450_000)).unwrap(),
            Kilohertz::new(40_000),
            Mbm::new(2000),
            Set::EMPTY,
        ),
        Rule::new(
            FrequencySpan::new(Kilohertz::new(2_440_000), Kilohertz::new(2_483_500)).unwrap(),
            Kilohertz::new(40_000),
            Mbm::new(2000),
            Set::EMPTY,
        ),
    ];
    static UNSORTED: [Rule; 2] = [
        Rule::new(
            FrequencySpan::new(Kilohertz::new(5_150_000), Kilohertz::new(5_250_000)).unwrap(),
            Kilohertz::new(80_000),
            Mbm::new(2000),
            Set::EMPTY,
        ),
        Rule::new(
            FrequencySpan::new(Kilohertz::new(2_400_000), Kilohertz::new(2_483_500)).unwrap(),
            Kilohertz::new(40_000),
            Mbm::new(2000),
            Set::EMPTY,
        ),
    ];
    let country = Country::new(*b"XX").unwrap();
    assert_eq!(
        RegulatoryDomain::new(country, &OVERLAP),
        Err(InvalidDomain::Overlapping { index: 1 })
    );
    assert_eq!(
        RegulatoryDomain::new(country, &UNSORTED),
        Err(InvalidDomain::Overlapping { index: 1 })
    );
}

#[test]
fn permits_a_channel_inside_a_rule_with_its_ceiling() {
    let permitted = domain().permit(Span(2_427_000, 2_447_000)).unwrap();
    assert_eq!(permitted.initiate(), Initiate::Allowed);
    assert_eq!(permitted.eirp_limit().get(), 2000);
}

#[test]
fn refuses_a_channel_partly_outside_the_rules() {
    assert_eq!(
        domain().permit(Span(2_473_000, 2_495_000)).unwrap_err(),
        Refused::NotAllocated
    );
    assert_eq!(
        domain().permit(Span(900_000, 910_000)).unwrap_err(),
        Refused::NotAllocated
    );
}

#[test]
fn refuses_a_channel_wider_than_its_rule() {
    assert_eq!(
        domain().permit(Span(2_400_000, 2_480_000)).unwrap_err(),
        Refused::Bandwidth
    );
}

#[test]
fn no_initiating_radiation_is_passive_only() {
    let permitted = domain().permit(Span(5_170_000, 5_190_000)).unwrap();
    assert_eq!(permitted.initiate(), Initiate::PassiveOnly);
}

#[test]
fn dfs_channels_are_refused() {
    assert_eq!(
        domain().permit(Span(5_250_000, 5_270_000)).unwrap_err(),
        Refused::RadarDetectionRequired
    );
}

#[test]
fn a_channel_across_touching_rules_takes_the_least_ceiling_and_every_flag() {
    // Spans two rules: the NO-IR one at 23 dBm and the DFS one at 20 dBm.
    assert_eq!(
        domain().permit(Span(5_240_000, 5_260_000)).unwrap_err(),
        Refused::RadarDetectionRequired
    );
    static TOUCHING: [Rule; 2] = [
        Rule::new(
            FrequencySpan::new(Kilohertz::new(2_400_000), Kilohertz::new(2_440_000)).unwrap(),
            Kilohertz::new(40_000),
            Mbm::new(2000),
            Set::EMPTY,
        ),
        Rule::new(
            FrequencySpan::new(Kilohertz::new(2_440_000), Kilohertz::new(2_483_500)).unwrap(),
            Kilohertz::new(40_000),
            Mbm::new(1000),
            RuleFlag::NoIr.set(),
        ),
    ];
    let touching = RegulatoryDomain::new(Country::new(*b"XX").unwrap(), &TOUCHING).unwrap();
    let permitted = touching.permit(Span(2_430_000, 2_450_000)).unwrap();
    assert_eq!(permitted.eirp_limit().get(), 1000);
    assert_eq!(permitted.initiate(), Initiate::PassiveOnly);
}

#[test]
fn a_gap_between_rules_refuses() {
    static GAP: [Rule; 2] = [
        Rule::new(
            FrequencySpan::new(Kilohertz::new(2_400_000), Kilohertz::new(2_440_000)).unwrap(),
            Kilohertz::new(40_000),
            Mbm::new(2000),
            Set::EMPTY,
        ),
        Rule::new(
            FrequencySpan::new(Kilohertz::new(2_441_000), Kilohertz::new(2_483_500)).unwrap(),
            Kilohertz::new(40_000),
            Mbm::new(2000),
            Set::EMPTY,
        ),
    ];
    let gap = RegulatoryDomain::new(Country::new(*b"XX").unwrap(), &GAP).unwrap();
    assert_eq!(
        gap.permit(Span(2_430_000, 2_450_000)).unwrap_err(),
        Refused::NotAllocated
    );
}

#[test]
fn ceiling_is_the_least_of_domain_less_antenna_chip_and_owner_cap() {
    let permitted = domain().permit(Span(2_427_000, 2_447_000)).unwrap();
    assert_eq!(permitted.tx_ceiling(NO_LIMITS).get(), 2000);
    let board = PowerLimits {
        antenna_gain: MilliBel::new(300),
        ..NO_LIMITS
    };
    assert_eq!(permitted.tx_ceiling(board).get(), 1700);
    let chip = PowerLimits {
        chip_maximum: Mbm::new(1500),
        ..board
    };
    assert_eq!(permitted.tx_ceiling(chip).get(), 1500);
    let capped = PowerLimits {
        owner_cap: Some(Mbm::new(1000)),
        ..chip
    };
    assert_eq!(permitted.tx_ceiling(capped).get(), 1000);
    let loose_cap = PowerLimits {
        owner_cap: Some(Mbm::new(1900)),
        ..chip
    };
    assert_eq!(permitted.tx_ceiling(loose_cap).get(), 1500);
}

#[test]
fn ceiling_rounds_down_to_the_unit() {
    assert_eq!(Mbm::new(1799).quarter_dbm().get(), 71);
    assert_eq!(Mbm::new(1799).dbm(), Dbm::new(17));
    assert_eq!(Mbm::new(-1).quarter_dbm().get(), -1);
    assert_eq!(Mbm::new(100_000).quarter_dbm().get(), i8::MAX);
    assert_eq!(Mbm::new(-100_000).dbm(), Dbm::new(i8::MIN));
}

#[test]
fn indoor_only_rules_are_reported() {
    static INDOOR: [Rule; 1] = [Rule::new(
        FrequencySpan::new(Kilohertz::new(5_150_000), Kilohertz::new(5_250_000)).unwrap(),
        Kilohertz::new(80_000),
        Mbm::new(2300),
        RuleFlag::NoOutdoor.set(),
    )];
    let indoor = RegulatoryDomain::new(Country::new(*b"XX").unwrap(), &INDOOR).unwrap();
    assert!(
        indoor
            .permit(Span(5_170_000, 5_190_000))
            .unwrap()
            .indoor_only()
    );
    assert!(
        !domain()
            .permit(Span(2_427_000, 2_447_000))
            .unwrap()
            .indoor_only()
    );
}

#[test]
fn germany_permits_the_2_4_ghz_channels_one_to_thirteen_and_not_fourteen() {
    const GERMANY: RegulatoryDomain = match Country::new(*b"DE") {
        Ok(country) => RegulatoryDomain::of(country).unwrap(),
        Err(_) => panic!("a country"),
    };
    let germany = GERMANY;
    for number in 1..=13_u32 {
        let centre = 2_407_000 + 5_000 * number;
        let permitted = germany
            .permit(Span(centre - 10_000, centre + 10_000))
            .unwrap();
        assert_eq!(permitted.initiate(), Initiate::Allowed);
        assert_eq!(permitted.eirp_limit().get(), 2000);
    }
    assert_eq!(
        germany.permit(Span(2_473_000, 2_495_000)).unwrap_err(),
        Refused::NotAllocated
    );
    // 5 GHz channel 52 (DFS) is refused; channel 36 is permitted indoors only.
    assert_eq!(
        germany.permit(Span(5_250_000, 5_270_000)).unwrap_err(),
        Refused::RadarDetectionRequired
    );
    assert!(
        germany
            .permit(Span(5_170_000, 5_190_000))
            .unwrap()
            .indoor_only()
    );
}

#[test]
fn a_country_without_generated_rules_has_no_domain() {
    assert!(RegulatoryDomain::of(Country::new(*b"ZZ").unwrap()).is_none());
}

#[test]
fn a_hopping_radio_is_bounded_by_the_width_of_one_hop() {
    #[derive(Clone, Copy, Debug)]
    struct Hopper;
    impl RadioChannel for Hopper {
        fn span(&self) -> FrequencySpan {
            FrequencySpan::new(Kilohertz::new(2_400_000), Kilohertz::new(2_483_500)).unwrap()
        }
        fn bandwidth(&self) -> Kilohertz {
            Kilohertz::new(2_000)
        }
    }
    // The 83.5 MHz band exceeds the 40 MHz rule, one 2 MHz hop does not.
    let permitted = domain().permit(Hopper).unwrap();
    assert_eq!(permitted.eirp_limit().get(), 2000);
    assert_eq!(
        domain().permit(Span(2_400_000, 2_483_500)).unwrap_err(),
        Refused::Bandwidth
    );
}

#[test]
fn span_width_covers_the_entire_u32_domain_without_overflow() {
    for (low, high) in [(0, u32::MAX), (u32::MAX - 1, u32::MAX), (0, 1)] {
        let span = FrequencySpan::new(Kilohertz::new(low), Kilohertz::new(high)).unwrap();
        assert_eq!(span.width().get(), high.checked_sub(low).unwrap());
    }
    assert_eq!(
        FrequencySpan::new(Kilohertz::new(u32::MAX), Kilohertz::new(0)),
        None
    );
    assert_eq!(
        FrequencySpan::new(Kilohertz::new(u32::MAX), Kilohertz::new(u32::MAX)),
        None
    );
}

#[test]
fn overlap_reports_the_later_rules_index_after_a_valid_prefix() {
    const MANY: &[Rule] = &[
        Rule::new(
            FrequencySpan::new(Kilohertz::new(0), Kilohertz::new(1)).unwrap(),
            Kilohertz::new(1),
            Mbm::new(0),
            Set::EMPTY,
        ),
        Rule::new(
            FrequencySpan::new(Kilohertz::new(1), Kilohertz::new(2)).unwrap(),
            Kilohertz::new(1),
            Mbm::new(0),
            Set::EMPTY,
        ),
        Rule::new(
            FrequencySpan::new(Kilohertz::new(1), Kilohertz::new(3)).unwrap(),
            Kilohertz::new(1),
            Mbm::new(0),
            Set::EMPTY,
        ),
    ];
    assert_eq!(
        RegulatoryDomain::new(Country::new(*b"XX").unwrap(), MANY),
        Err(InvalidDomain::Overlapping { index: 2 })
    );
    assert!(RegulatoryDomain::new(Country::new(*b"XX").unwrap(), &[]).is_ok());
}

#[test]
fn power_rounding_matches_euclidean_division_at_boundaries() {
    for mbm in (i32::MIN..=i32::MIN + 200)
        .chain(-13_000..=13_000)
        .chain(i32::MAX - 200..=i32::MAX)
    {
        let expected = |unit| mbm.div_euclid(unit).clamp(i8::MIN.into(), i8::MAX.into()) as i8;
        assert_eq!(Mbm::new(mbm).quarter_dbm().get(), expected(25), "{mbm}");
        assert_eq!(Mbm::new(mbm).dbm().get(), expected(100), "{mbm}");
    }
}

#[test]
fn a_quarter_is_rounded_down_to_whole_dbm_and_the_lesser_of_two_is_taken() {
    for quarters in i8::MIN..=i8::MAX {
        let power = QuarterDbm::new(quarters);
        assert_eq!(power.dbm().get(), quarters.div_euclid(4));
        assert_eq!(power.at_most(QuarterDbm::new(50)).get(), quarters.min(50));
    }
}

#[test]
fn a_channel_is_as_wide_as_its_rule_admits_and_no_wider() {
    assert!(domain().permit(Span(2_402_000, 2_442_000)).is_ok());
    assert_eq!(
        domain().permit(Span(2_402_000, 2_442_001)).unwrap_err(),
        Refused::Bandwidth
    );
}
