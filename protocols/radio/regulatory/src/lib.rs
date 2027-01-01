#![no_std]
#![forbid(unsafe_code)]

//! Which channels a country permits, and at what power.
//!
//! A [`RegulatoryDomain`] holds the rules of one [`Country`]: frequency spans
//! with a power limit and flags. A protocol crate implements [`RadioChannel`]
//! for its channel type; [`RegulatoryDomain::permit`] returns the channel as a
//! [`Permitted`], the only value a tune, install, scan or transmission takes.
//! Without a domain nothing is permitted.
//!
//! ```compile_fail,E0451
//! # use oer_protocols_radio_regulatory::{Country, Initiate, Mbm, Permitted};
//! # fn make<C>(channel: C) -> Permitted<C> {
//! Permitted { channel, country: Country::new(*b"DE").unwrap(), ceiling: Mbm::new(2000), initiate: Initiate::Allowed, indoor_only: false }
//! # }
//! ```

use oer_portable_values_bounded::{Set, bits::U8};
use oer_portable_values_power::Dbm;

/// The domains of `facts/domains.toml`, rendered by the crate's recipe.
pub mod generated {
    include!(concat!(env!("OUT_DIR"), "/domains.rs"));
}

#[cfg(test)]
mod tests;

/// An ISO 3166-1 alpha-2 country code, two uppercase ASCII letters.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Country([u8; 2]);

/// A country code that is not two uppercase ASCII letters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidCountry;

impl Country {
    /// The country of `code`, when it is two uppercase ASCII letters.
    pub const fn new(code: [u8; 2]) -> Result<Self, InvalidCountry> {
        if code[0].is_ascii_uppercase() && code[1].is_ascii_uppercase() {
            Ok(Self(code))
        } else {
            Err(InvalidCountry)
        }
    }

    /// The two letters.
    pub const fn code(self) -> [u8; 2] {
        self.0
    }
}

/// A frequency, or a width between two, in kHz.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Kilohertz(u32);

impl Kilohertz {
    /// `khz` kilohertz.
    pub const fn new(khz: u32) -> Self {
        Self(khz)
    }

    /// Its number of kilohertz.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// A span of frequencies, `low` below `high`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct FrequencySpan {
    low: Kilohertz,
    high: Kilohertz,
}

impl FrequencySpan {
    /// The span from `low` to `high`, when it is not empty.
    pub const fn new(low: Kilohertz, high: Kilohertz) -> Option<Self> {
        if low.0 < high.0 {
            Some(Self { low, high })
        } else {
            None
        }
    }

    /// The lower edge.
    pub const fn low(self) -> Kilohertz {
        self.low
    }

    /// The upper edge.
    pub const fn high(self) -> Kilohertz {
        self.high
    }

    /// The width.
    pub const fn width(self) -> Kilohertz {
        // Construction guarantees high > low; abs_diff is total on u32.
        Kilohertz(self.high.0.abs_diff(self.low.0))
    }
}

oer_portable_values_bounded::members! {
    /// What a rule restricts besides power; a rule holds a set of them.
    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    pub enum RuleFlag {
        /// No initiating radiation: listen only, never transmit first.
        NoIr,
        /// Dynamic frequency selection applies.
        Dfs,
        /// Indoor use only.
        NoOutdoor,
    }
}

/// One frequency span of a country with its limits.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Rule {
    span: FrequencySpan,
    widest: Kilohertz,
    max_eirp: Mbm,
    flags: Set<RuleFlag>,
}

impl Rule {
    /// A rule: the widest channel `widest`, the EIRP limit
    /// `max_eirp`.
    pub const fn new(
        span: FrequencySpan,
        widest: Kilohertz,
        max_eirp: Mbm,
        flags: Set<RuleFlag>,
    ) -> Self {
        Self {
            span,
            widest,
            max_eirp,
            flags,
        }
    }

    /// The frequencies the rule covers.
    pub const fn span(&self) -> FrequencySpan {
        self.span
    }
}

/// Why a list of rules is not a domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvalidDomain {
    /// Rule `index` starts below the end of the rule before it.
    Overlapping { index: usize },
}

/// The rules of one country: sorted by frequency and disjoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RegulatoryDomain {
    country: Country,
    rules: &'static [Rule],
}

impl RegulatoryDomain {
    /// The domain of `country`, when `rules` are sorted and disjoint (touching
    /// spans are allowed).
    pub const fn new(country: Country, rules: &'static [Rule]) -> Result<Self, InvalidDomain> {
        let mut rest = rules;
        while let [previous, tail @ ..] = rest {
            if let [next, ..] = tail
                && next.span.low.0 < previous.span.high.0
            {
                return Err(InvalidDomain::Overlapping {
                    index: rules.len().abs_diff(tail.len()),
                });
            }
            rest = tail;
        }
        Ok(Self { country, rules })
    }

    /// The country.
    pub const fn country(&self) -> Country {
        self.country
    }

    /// The rules, by ascending frequency.
    pub const fn rules(&self) -> &'static [Rule] {
        self.rules
    }

    /// The domain of `country` among the generated ones.
    pub const fn of(country: Country) -> Option<Self> {
        let [first, second] = country.0;
        let mut domains = generated::DOMAINS;
        while let [domain, rest @ ..] = domains {
            let [one, other] = domain.country.0;
            if one == first && other == second {
                return Some(*domain);
            }
            domains = rest;
        }
        None
    }

    /// `channel`, when the domain permits it.
    ///
    /// The channel's whole span must lie in rules that touch each other, and
    /// each of them must admit its width. The ceiling is the least EIRP of
    /// those rules. A NO-IR rule makes the channel [`Initiate::PassiveOnly`];
    /// a DFS rule refuses it.
    ///
    /// # Errors
    ///
    /// Why it does not.
    pub fn permit<C: RadioChannel>(&self, channel: C) -> Result<Permitted<C>, Refused> {
        self.permit_span(channel, channel.span(), channel.bandwidth())
    }

    /// The same of a `channel` whose frequencies its caller names: a constant is made so, where
    /// [`RadioChannel`] cannot be asked.
    ///
    /// # Errors
    ///
    /// As [`Self::permit`].
    pub const fn permit_span<C: Copy>(
        &self,
        channel: C,
        span: FrequencySpan,
        width: Kilohertz,
    ) -> Result<Permitted<C>, Refused> {
        let mut covered_to = span.low.0;
        let mut ceiling = Mbm::new(i32::MAX);
        let mut flags = Set::EMPTY;
        let mut rules = self.rules;
        while let [rule, rest @ ..] = rules {
            rules = rest;
            if rule.span.high.0 <= covered_to {
                continue;
            }
            if rule.span.low.0 > covered_to {
                break;
            }
            if width.0 > rule.widest.0 {
                return Err(Refused::Bandwidth);
            }
            ceiling = ceiling.at_most(rule.max_eirp);
            flags = flags.union(rule.flags);
            covered_to = rule.span.high.0;
            if covered_to >= span.high.0 {
                break;
            }
        }
        if covered_to < span.high.0 {
            return Err(Refused::NotAllocated);
        }
        if flags.includes(RuleFlag::Dfs.set()) {
            return Err(Refused::RadarDetectionRequired);
        }
        let initiate = if flags.includes(RuleFlag::NoIr.set()) {
            Initiate::PassiveOnly
        } else {
            Initiate::Allowed
        };
        Ok(Permitted {
            channel,
            country: self.country,
            ceiling,
            initiate,
            indoor_only: flags.includes(RuleFlag::NoOutdoor.set()),
        })
    }
}

/// A domain that permits the whole 2.4 GHz and 5 GHz range at 30 dBm, for the
/// tests of crates that take a [`Permitted`] channel.
#[cfg(feature = "test-support")]
pub const TEST_DOMAIN: RegulatoryDomain = {
    const RULES: &[Rule] = &[
        Rule::new(
            match FrequencySpan::new(Kilohertz::new(2_400_000), Kilohertz::new(2_500_000)) {
                Some(span) => span,
                None => panic!("test span"),
            },
            Kilohertz::new(40_000),
            Mbm::new(3000),
            Set::EMPTY,
        ),
        Rule::new(
            match FrequencySpan::new(Kilohertz::new(5_100_000), Kilohertz::new(5_900_000)) {
                Some(span) => span,
                None => panic!("test span"),
            },
            Kilohertz::new(160_000),
            Mbm::new(3000),
            Set::EMPTY,
        ),
    ];
    RegulatoryDomain {
        country: Country(*b"ZZ"),
        rules: RULES,
    }
};

/// A channel of some protocol, as frequencies.
pub trait RadioChannel: Copy {
    /// Every frequency the channel occupies.
    fn span(&self) -> FrequencySpan;

    /// The width of one transmission, which a rule's bandwidth limit bounds.
    /// A channel that is one transmission wide leaves this as its span; a
    /// radio that hops over a band names the width of one hop.
    fn bandwidth(&self) -> Kilohertz {
        self.span().width()
    }
}

/// Whether a radio may start a transmission on a permitted channel.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Initiate {
    /// Transmit as the protocol allows.
    Allowed,
    /// Listen only: never transmit first, send no probe request or beacon.
    PassiveOnly,
}

/// Why a domain does not permit a channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    /// A part of the channel lies outside every rule.
    NotAllocated,
    /// The channel is wider than a rule it lies in admits.
    Bandwidth,
    /// The channel is in a DFS band and no radar detection exists.
    RadarDetectionRequired,
}

/// A channel its domain permits. Only [`RegulatoryDomain::permit`] makes one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Permitted<C> {
    channel: C,
    country: Country,
    ceiling: Mbm,
    initiate: Initiate,
    indoor_only: bool,
}

impl<C: Copy> Permitted<C> {
    /// The channel.
    #[optimize(speed)] pub const fn channel(&self) -> C {
        self.channel
    }

    /// The country that permits it.
    pub const fn country(&self) -> Country {
        self.country
    }

    /// Whether the radio may start a transmission on it.
    pub const fn initiate(&self) -> Initiate {
        self.initiate
    }

    /// Whether the rules allow the channel indoors only.
    pub const fn indoor_only(&self) -> bool {
        self.indoor_only
    }

    /// The rule's EIRP limit.
    pub const fn eirp_limit(&self) -> Mbm {
        self.ceiling
    }

    /// The conducted power that no transmission on this channel exceeds under `limits`.
    pub const fn tx_ceiling(&self, limits: PowerLimits) -> Mbm {
        let ceiling = self
            .ceiling
            .less(limits.antenna_gain)
            .at_most(limits.chip_maximum);
        match limits.owner_cap {
            Some(cap) => ceiling.at_most(cap),
            None => ceiling,
        }
    }
}

/// A power in mBm, hundredths of a dBm: the unit of the domains' limits.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Mbm(i32);

impl Mbm {
    /// `mbm` hundredths of a dBm.
    pub const fn new(mbm: i32) -> Self {
        Self(mbm)
    }

    /// The hundredths of a dBm.
    pub const fn get(self) -> i32 {
        self.0
    }

    /// The lesser of the two.
    #[must_use]
    pub const fn at_most(self, limit: Self) -> Self {
        if limit.0 < self.0 { limit } else { self }
    }

    /// The power that an antenna of `gain` radiates as this one, saturated.
    #[must_use]
    pub const fn less(self, gain: MilliBel) -> Self {
        Self(self.0.saturating_sub(gain.0))
    }

    /// In quarters of a dBm, rounded down and saturated.
    pub const fn quarter_dbm(self) -> QuarterDbm {
        // Of a negative x, !x is -1-x: the quotient complemented rounds down, and nothing overflows.
        QuarterDbm(octet(if self.0 < 0 {
            !(!self.0 / 25)
        } else {
            self.0 / 25
        }))
    }

    /// In whole dBm, rounded down and saturated: what an element states of a power.
    pub const fn dbm(self) -> Dbm {
        Dbm::new(octet(if self.0 < 0 {
            !(!self.0 / 100)
        } else {
            self.0 / 100
        }))
    }
}

/// `units`, saturated to a signed octet.
const fn octet(units: i32) -> i8 {
    if units > i8::MAX as i32 {
        i8::MAX
    } else if units < i8::MIN as i32 {
        i8::MIN
    } else {
        // Within an octet by the two checks above.
        U8::<8>::field_u32::<0>(units.cast_unsigned())
            .get()
            .cast_signed()
    }
}

/// A gain in mB, hundredths of a dB: what lies between two powers.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MilliBel(i32);

impl MilliBel {
    /// `mb` hundredths of a dB.
    pub const fn new(mb: i32) -> Self {
        Self(mb)
    }
}

/// A power in quarters of a dBm, as a signed octet holds it: the unit of a radio's targets.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct QuarterDbm(i8);

impl QuarterDbm {
    /// `quarters` of a dBm.
    pub const fn new(quarters: i8) -> Self {
        Self(quarters)
    }

    /// The quarters of a dBm.
    pub const fn get(self) -> i8 {
        self.0
    }

    /// The lesser of the two.
    #[must_use]
    pub const fn at_most(self, limit: Self) -> Self {
        if limit.0 < self.0 { limit } else { self }
    }

    /// In whole dBm, rounded down.
    pub const fn dbm(self) -> Dbm {
        Dbm::new(self.0 >> 2)
    }

    /// In mBm.
    pub const fn mbm(self) -> Mbm {
        Mbm((self.0 as i32).wrapping_mul(25))
    }
}

/// What besides the domain bounds transmit power.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PowerLimits {
    /// The board's antenna gain, subtracted from the domain's EIRP.
    pub antenna_gain: MilliBel,
    /// The most the chip conducts.
    pub chip_maximum: Mbm,
    /// A cap the owner sets, such as a laboratory limit.
    pub owner_cap: Option<Mbm>,
}
