//! Caller-selected AP advertisements, independent of silicon and peer state.
//!
//! Fixed record capacities preserve the implemented beacon/association format.
//! The chip profile chooses values; these types validate and encode them.
//! WMM advertisements use the extension's wire codec and the same typed
//! category selector as received parameter sets.

use oer_portable_values_bounded::Set;

use crate::{
    channel::{Band, Channel},
    extensions::wmm::WmmParameterSet,
    he::HeAdvertisement,
    ht::HtLocalCapabilities,
    phy::LegacyRate,
    rates::{AdvertisedRate, SupportedRate},
    security::LinkProtection,
};

/// The Supported Rates and Extended Supported Rates records of this AP.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LegacyRates {
    supported: [AdvertisedRate; Self::SUPPORTED],
    extended: [AdvertisedRate; Self::EXTENDED],
}

impl LegacyRates {
    const SUPPORTED: usize = 8;
    const EXTENDED: usize = 4;
    /// The records' lengths, as their elements carry them.
    pub(crate) const SUPPORTED_LEN: u8 = crate::encoding::octet::<{ Self::SUPPORTED }>();
    pub(crate) const EXTENDED_LEN: u8 = crate::encoding::octet::<{ Self::EXTENDED }>();

    /// The twelve non-HT rates of 2.4 GHz, those of DSSS and HR/DSSS basic.
    pub const DSSS_BASIC: Self = {
        use AdvertisedRate::{Basic, Other};
        use SupportedRate::{
            Cck5M5, Cck11M, Dsss1M, Dsss2M, Ofdm6M, Ofdm9M, Ofdm12M, Ofdm18M, Ofdm24M, Ofdm36M,
            Ofdm48M, Ofdm54M,
        };
        Self::new(
            [
                Basic(Cck5M5),
                Basic(Cck11M),
                Basic(Dsss1M),
                Basic(Dsss2M),
                Other(Ofdm6M),
                Other(Ofdm12M),
                Other(Ofdm24M),
                Other(Ofdm48M),
            ],
            [
                Other(Ofdm54M),
                Other(Ofdm9M),
                Other(Ofdm18M),
                Other(Ofdm36M),
            ],
        )
    };

    /// The rates of the two elements, in the order in which they go.
    pub const fn new(
        supported: [AdvertisedRate; Self::SUPPORTED],
        extended: [AdvertisedRate; Self::EXTENDED],
    ) -> Self {
        Self {
            supported,
            extended,
        }
    }

    /// The Supported Rates element's value.
    pub(crate) fn supported(&self) -> [u8; Self::SUPPORTED] {
        self.supported.map(AdvertisedRate::octet)
    }

    /// The Extended Supported Rates element's value.
    pub(crate) fn extended(&self) -> [u8; Self::EXTENDED] {
        self.extended.map(AdvertisedRate::octet)
    }

    /// The rates that it names.
    pub fn all(&self) -> Set<SupportedRate> {
        Set::of_each(self.advertised().map(AdvertisedRate::rate))
    }

    /// Those of them that every station of the BSS has.
    pub fn basic(&self) -> Set<SupportedRate> {
        Set::of_each(self.advertised().filter_map(|advertised| match advertised {
            AdvertisedRate::Basic(rate) => Some(rate),
            AdvertisedRate::Other(_) => None,
        }))
    }

    fn advertised(&self) -> impl Iterator<Item = AdvertisedRate> {
        self.supported.into_iter().chain(self.extended)
    }
}

/// The channel of a BSS that an [`Advertisement`] can be sent on, with the rate that every station of
/// the BSS has there: the proof that the two belong together, which the frame writers take.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApChannel {
    channel: Channel,
    rate: LegacyRate,
}

impl ApChannel {
    /// `channel`, for a BSS that sends `advertisement`. `None`: the band carries no basic rate of the
    /// advertisement's, or it is the 5 GHz one, which does not carry a DSSS or HR/DSSS rate (1, 2, 5.5
    /// or 11 Mbit/s) that the advertisement names.
    pub const fn new(channel: Channel, advertisement: &Advertisement) -> Option<Self> {
        let rates = &advertisement.legacy_rates;
        let (supported, extended) = (&rates.supported, &rates.extended);
        match channel.band() {
            Band::Ghz2_4 => {}
            Band::Ghz5 if names_dsss(supported) || names_dsss(extended) => return None,
            Band::Ghz5 => {}
        }
        match lowest_basic(extended, lowest_basic(supported, None)) {
            Some(rate) => Some(Self { channel, rate }),
            None => None,
        }
    }

    /// The channel.
    pub const fn get(self) -> Channel {
        self.channel
    }

    /// The lowest basic rate: the access point's own frames go at it, and its group's.
    pub const fn rate(self) -> LegacyRate {
        self.rate
    }
}

/// Whether an element's rates name a DSSS or HR/DSSS one.
const fn names_dsss(mut rates: &[AdvertisedRate]) -> bool {
    while let [advertised, rest @ ..] = rates {
        if !advertised.rate().rate().is_ofdm() {
            return true;
        }
        rates = rest;
    }
    false
}

/// The lowest of `lowest` and an element's basic rates.
const fn lowest_basic(
    mut rates: &[AdvertisedRate],
    mut lowest: Option<LegacyRate>,
) -> Option<LegacyRate> {
    while let [advertised, rest @ ..] = rates {
        rates = rest;
        if let AdvertisedRate::Basic(rate) = advertised {
            let rate = rate.rate();
            lowest = match lowest {
                Some(other) if other.data_rate().kbps() <= rate.data_rate().kbps() => Some(other),
                Some(_) | None => Some(rate),
            };
        }
    }
    lowest
}

/// One coherent local advertisement used by AP discovery and association.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Advertisement {
    pub legacy_rates: LegacyRates,
    pub ht: HtLocalCapabilities,
    /// What the clients contend by.
    pub wmm: WmmParameterSet,
    /// What its networks of 20 MHz say of HE; none of an access point without it.
    pub he: Option<HeAdvertisement>,
    capability_information: crate::management::CapabilityInformation,
}

impl Advertisement {
    /// An access point without HE ([`Self::with_he`]).
    /// Privacy belongs to the selected security mode, not the hardware profile.
    pub const fn new(
        legacy_rates: LegacyRates,
        ht: HtLocalCapabilities,
        wmm: WmmParameterSet,
        capability_information: crate::management::CapabilityInformation,
    ) -> Option<Self> {
        // Privacy belongs to the security mode: `None` when it is set.
        if capability_information.privacy() {
            return None;
        }
        Some(Self {
            legacy_rates,
            ht,
            wmm,
            he: None,
            capability_information,
        })
    }

    /// The same with `he`.
    #[must_use]
    pub const fn with_he(self, he: HeAdvertisement) -> Self {
        Self {
            he: Some(he),
            ..self
        }
    }

    /// The Capability Information field under `security`: its Privacy
    /// subfield is the security mode's.
    pub const fn capabilities(
        &self,
        security: LinkProtection,
    ) -> crate::management::CapabilityInformation {
        self.capability_information
            .with_privacy(matches!(security, LinkProtection::Ccmp))
    }
}

#[cfg(test)]
pub(crate) mod tests;
