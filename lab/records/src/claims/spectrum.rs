//! The radio environment as frequency ranges.
//!
//! A lease that uses the radio claims the range it occupies with two
//! properties: what it needs from others there (`strict`: nobody transmits;
//! `tolerant`: nobody transmits noisily; `none`) and how it transmits
//! (`noisy`: a continuous carrier, transmission without CSMA, DTM or a
//! throughput flood; `normal`: protocol traffic; `none`: receive only). Two
//! claims conflict only where their ranges overlap: a strict need excludes any
//! transmission, a tolerant need excludes a noisy one.
//!
//! A range is the resource `spectrum:<low kHz>-<high kHz>:<need>:<emits>`,
//! claimed shared, so the state format is unchanged. Every such claim comes
//! with the coarse [`AIR`] claim, exclusive for a strict need or a noisy
//! transmission and shared otherwise. Arbiters without ranges order leases by
//! that claim alone, so a checkout that predates ranges still never overlaps
//! a strict measurement; two leases that both carry ranges are ordered by
//! their ranges instead.

use oer_protocols_ieee80211_contracts_lower_mac::RegulatedChannel;
use oer_protocols_ieee80211_wire::channel::Ghz2_4Channel;
use oer_protocols_radio_regulatory::{FrequencySpan, Kilohertz, RadioChannel as _};

use crate::claims::{AIR, Claim, Mode};

const PREFIX: &str = "spectrum:";

/// What a lease needs from other transmitters in its range.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Need {
    None,
    Tolerant,
    Strict,
}

/// How a lease transmits in its range.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Emits {
    None,
    Normal,
    Noisy,
}

/// A frequency range with how a lease uses it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Spectrum {
    pub span: FrequencySpan,
    pub need: Need,
    pub emits: Emits,
}

impl Spectrum {
    /// The 20 or 40 MHz of a 2.4 GHz Wi-Fi channel.
    pub fn wifi(channel: Ghz2_4Channel, need: Need, emits: Emits) -> Self {
        Self {
            span: RegulatedChannel::new(channel).span(),
            need,
            emits,
        }
    }

    /// Whether `inner` lies in this range, whatever either needs or sends.
    pub fn holds(&self, inner: &Self) -> bool {
        self.span.low() <= inner.span.low() && inner.span.high() <= self.span.high()
    }

    /// The claims of this range: the range and the coarse air claim.
    pub fn claims(&self) -> [Claim; 2] {
        let coarse = if self.need == Need::Strict || self.emits == Emits::Noisy {
            Mode::Exclusive
        } else {
            Mode::Shared
        };
        [
            Claim::shared(self.resource()),
            Claim {
                resource: AIR.to_owned(),
                mode: coarse,
            },
        ]
    }

    fn resource(&self) -> String {
        format!(
            "{PREFIX}{}-{}:{}:{}",
            self.span.low().get(),
            self.span.high().get(),
            match self.need {
                Need::None => "none",
                Need::Tolerant => "tolerant",
                Need::Strict => "strict",
            },
            match self.emits {
                Emits::None => "none",
                Emits::Normal => "normal",
                Emits::Noisy => "noisy",
            }
        )
    }

    /// The range `resource` names; none where it names none, and none where
    /// its low edge is not below its high one.
    pub(crate) fn parse(resource: &str) -> Option<Self> {
        let rest = resource.strip_prefix(PREFIX)?;
        let mut parts = rest.split(':');
        let (low, high) = parts.next()?.split_once('-')?;
        let need = match parts.next()? {
            "none" => Need::None,
            "tolerant" => Need::Tolerant,
            "strict" => Need::Strict,
            _ => return None,
        };
        let emits = match parts.next()? {
            "none" => Emits::None,
            "normal" => Emits::Normal,
            "noisy" => Emits::Noisy,
            _ => return None,
        };
        parts.next().is_none().then_some(())?;
        Some(Self {
            span: FrequencySpan::new(khz(low)?, khz(high)?)?,
            need,
            emits,
        })
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.span.low() <= other.span.high() && other.span.low() <= self.span.high()
    }

    /// Whether this range and `other` cannot be used at once.
    pub(crate) fn conflicts(&self, other: &Self) -> bool {
        let excludes = |needs: &Self, emits: &Self| match needs.need {
            Need::Strict => emits.emits != Emits::None,
            Need::Tolerant => emits.emits == Emits::Noisy,
            Need::None => false,
        };
        self.overlaps(other) && (excludes(self, other) || excludes(other, self))
    }

    /// Whether a lease holding this range may run work using `inner`.
    pub(crate) fn covers(&self, inner: &Self) -> bool {
        self.holds(inner) && self.need >= inner.need && self.emits >= inner.emits
    }
}

impl std::fmt::Display for Spectrum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "air {}-{} MHz ({} need, {} emission)",
            mhz(self.span.low().get()),
            mhz(self.span.high().get()),
            self.need.name(),
            self.emits.name()
        )
    }
}

impl Need {
    /// The need's name in a claim's text.
    fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Tolerant => "Tolerant",
            Self::Strict => "Strict",
        }
    }
}

impl Emits {
    /// The emission's name in a claim's text.
    fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Normal => "Normal",
            Self::Noisy => "Noisy",
        }
    }
}

/// The edge that a claim's text has.
fn khz(text: &str) -> Option<Kilohertz> {
    text.parse().ok().map(Kilohertz::new)
}

/// `khz` in MHz, exact: the whole megahertz and, where a remainder is
/// left, a point and its three digits without their trailing zeros.
fn mhz(khz: u32) -> String {
    let whole = khz / 1000;
    let rest = khz % 1000;
    if rest == 0 {
        return whole.to_string();
    }
    let digits = format!("{rest:03}");
    format!("{whole}.{}", digits.trim_end_matches('0'))
}

/// The first of `claims` that is a range by its name and holds none: an
/// arbiter would order its lease against no other range.
pub fn unreadable(claims: &[Claim]) -> Option<&Claim> {
    claims
        .iter()
        .find(|claim| is_range(&claim.resource) && Spectrum::parse(&claim.resource).is_none())
}

/// The ranges among `claims`.
pub fn ranges(claims: &[Claim]) -> Vec<Spectrum> {
    claims
        .iter()
        .filter_map(|claim| Spectrum::parse(&claim.resource))
        .collect()
}

pub fn is_range(resource: &str) -> bool {
    resource.starts_with(PREFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn over(low_khz: u32, high_khz: u32, need: Need, emits: Emits) -> Spectrum {
        Spectrum {
            span: FrequencySpan::new(Kilohertz::new(low_khz), Kilohertz::new(high_khz)).unwrap(),
            need,
            emits,
        }
    }

    /// The 2.4 GHz ISM band.
    fn band(need: Need, emits: Emits) -> Spectrum {
        over(2_400_000, 2_483_500, need, emits)
    }

    /// 2 MHz inside that band.
    fn narrow(need: Need, emits: Emits) -> Spectrum {
        over(2_424_000, 2_426_000, need, emits)
    }

    fn edges(range: Spectrum) -> (u32, u32) {
        (range.span.low().get(), range.span.high().get())
    }

    #[test]
    fn a_range_round_trips_through_its_resource() {
        let range = narrow(Need::Tolerant, Emits::Noisy);
        assert_eq!(edges(range), (2_424_000, 2_426_000));
        let [claim, air] = range.claims();
        assert_eq!(Spectrum::parse(&claim.resource), Some(range));
        assert_eq!(claim.mode, Mode::Shared);
        assert_eq!(
            air,
            Claim::exclusive(AIR),
            "noisy work excludes older arbiters' air"
        );
        assert!(Spectrum::parse("spectrum:1-2:loud:none").is_none());
    }

    #[test]
    fn a_range_whose_edges_are_exchanged_is_no_range_and_is_named() {
        let read = Claim::shared("spectrum:2424000-2426000:strict:none");
        let others = [Claim::exclusive(AIR), read.clone()];
        assert_eq!(unreadable(&others), None);
        for resource in [
            "spectrum:2426000-2424000:strict:none",
            "spectrum:2424000-2424000:strict:none",
            "spectrum:2424000-2426000:loud:none",
        ] {
            assert_eq!(Spectrum::parse(resource), None, "{resource}");
            let claim = Claim::shared(resource);
            assert_eq!(unreadable(&[read.clone(), claim.clone()]), Some(&claim));
        }
    }

    #[test]
    fn needs_exclude_transmissions_only_where_ranges_overlap() {
        use Emits as E;
        use Need as N;
        let calibration = band(N::Strict, E::Normal);
        let quiet_listener = band(N::Strict, E::None);
        let gatt = band(N::Tolerant, E::Normal);
        let peer_exchange = narrow(N::Tolerant, E::Normal);
        let air_check = narrow(N::Tolerant, E::Noisy);
        let five = over(5_150_000, 5_895_000, N::Strict, E::Noisy);

        assert!(
            calibration.conflicts(&gatt),
            "strict excludes any transmission"
        );
        assert!(
            !quiet_listener.conflicts(&band(N::Strict, E::None)),
            "listeners coexist"
        );
        assert!(!gatt.conflicts(&peer_exchange), "tolerant work coexists");
        assert!(gatt.conflicts(&air_check), "tolerant excludes noisy");
        assert!(!five.conflicts(&calibration), "disjoint bands");
        assert!(
            !over(2_404_000, 2_406_000, N::Strict, E::Normal).conflicts(&peer_exchange),
            "disjoint channels"
        );
    }

    #[test]
    fn a_range_s_text_is_its_exact_value() {
        for (khz, text) in [
            (2_412_000, "2412"),
            (2_483_500, "2483.5"),
            (2_412_050, "2412.05"),
            (2_400_001, "2400.001"),
            (0, "0"),
        ] {
            assert_eq!(mhz(khz), text, "{khz}");
        }
        let range = over(2_412_050, 2_483_500, Need::Strict, Emits::None);
        assert_eq!(
            range.to_string(),
            "air 2412.05-2483.5 MHz (Strict need, None emission)"
        );
        for (need, emits) in [
            (Need::None, Emits::None),
            (Need::Tolerant, Emits::Normal),
            (Need::Strict, Emits::Noisy),
        ] {
            assert_eq!(need.name(), format!("{need:?}"));
            assert_eq!(emits.name(), format!("{emits:?}"));
        }
    }

    #[test]
    fn a_wifi_channel_holds_its_halves_and_no_other_channel() {
        use oer_protocols_ieee80211_wire::channel::ChannelWidth;
        let on = |primary, width| {
            let channel = Ghz2_4Channel::new(primary, width).unwrap();
            Spectrum::wifi(channel, Need::Strict, Emits::Normal)
        };
        let wide = on(9, ChannelWidth::Mhz40Above);
        assert_eq!(edges(wide), (2_442_000, 2_482_000));
        assert!(wide.holds(&on(13, ChannelWidth::Mhz40Below)), "the same 40");
        assert!(wide.holds(&on(9, ChannelWidth::Mhz20)));
        assert!(wide.holds(&on(13, ChannelWidth::Mhz20)));
        assert!(!wide.holds(&on(8, ChannelWidth::Mhz20)));
        assert!(!on(13, ChannelWidth::Mhz20).holds(&wide));
    }

    #[test]
    fn a_wider_and_stronger_range_covers_a_narrower_one() {
        let outer = band(Need::Strict, Emits::Noisy);
        assert!(outer.covers(&narrow(Need::Tolerant, Emits::Normal)));
        assert!(!band(Need::Tolerant, Emits::Normal).covers(&outer));
    }
}
