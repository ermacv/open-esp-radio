//! Portable EDCA records of a VIF's access categories. A backend's queues
//! keep their contention window and draw their backoff below the lower-MAC
//! port.

use oer_protocols_ieee80211_wire::extensions::wmm::{WmmAcParameters, WmmParameterSet};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
use oer_protocols_ieee80211_wire::tsf::TimeUnits;

use crate::ByCategory;

/// An AC's advertised contention and locally configured MSDU lifetime.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EdcaAcParameters {
    /// Contention, admission-control and TXOP fields advertised on air.
    pub wmm: WmmAcParameters,
    /// The longest that an MSDU is kept.
    pub msdu_lifetime: oer_portable_time_values::Duration,
}

/// A VIF's complete EDCA table. Lifetimes are local MIB attributes, not
/// fields of the on-air WMM Parameter Element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EdcaParameterSet {
    wmm: WmmParameterSet,
    msdu_lifetimes: ByCategory<oer_portable_time_values::Duration>,
}

impl EdcaParameterSet {
    /// Default and largest standard MSDU retention time (500 TUs).
    // SOURCE: IEEE Std 802.11-2024, Annex C, the default of dot11EDCATableMSDULifetime, a station's,
    // and of dot11QAPEDCATableMSDULifetime, an access point's.
    pub const DEFAULT_MSDU_LIFETIME: oer_portable_time_values::Duration =
        Self::LONGEST_MSDU_LIFETIME.span();
    /// The same as it is told, in time units.
    pub const LONGEST_MSDU_LIFETIME: TimeUnits = TimeUnits::new(500);

    /// Non-AP defaults before a BSS is known.
    // SOURCE: `WmmParameterSet::WMM_DEFAULT`'s.
    pub const WMM_DEFAULT: Self = Self::from_wmm(WmmParameterSet::WMM_DEFAULT);

    /// A lifetime a category. SupportedEdca validates the whole table
    /// before it can be installed.
    pub const fn new(
        wmm: WmmParameterSet,
        msdu_lifetimes: ByCategory<oer_portable_time_values::Duration>,
    ) -> Self {
        Self {
            wmm,
            msdu_lifetimes,
        }
    }

    /// Convert MIB lifetime values in time units
    /// (`dot11EDCATableMSDULifetime` of a station, `dot11QAPEDCATableMSDULifetime` of an
    /// access point, IEEE Std 802.11-2024, Annex C) at the record boundary. From when an
    /// MSDU's age counts is the engine's.
    pub const fn from_time_units(
        wmm: WmmParameterSet,
        lifetimes: ByCategory<oer_protocols_ieee80211_wire::tsf::TimeUnits>,
    ) -> Self {
        let ByCategory {
            best_effort,
            background,
            video,
            voice,
        } = lifetimes;
        Self::new(
            wmm,
            ByCategory {
                best_effort: best_effort.span::<oer_portable_time_values::Monotonic>(),
                background: background.span::<oer_portable_time_values::Monotonic>(),
                video: video.span::<oer_portable_time_values::Monotonic>(),
                voice: voice.span::<oer_portable_time_values::Monotonic>(),
            },
        )
    }

    /// Advertised contention with the standard local lifetime for each AC.
    pub const fn from_wmm(wmm: WmmParameterSet) -> Self {
        Self::new(
            wmm,
            ByCategory {
                best_effort: Self::DEFAULT_MSDU_LIFETIME,
                background: Self::DEFAULT_MSDU_LIFETIME,
                video: Self::DEFAULT_MSDU_LIFETIME,
                voice: Self::DEFAULT_MSDU_LIFETIME,
            },
        )
    }

    /// Advertised fields, excluding the local lifetime attributes.
    #[optimize(speed)] pub const fn wmm(self) -> WmmParameterSet {
        self.wmm
    }

    /// The lifetime of an MSDU of this access category: at a station its
    /// dot11EDCATableMSDULifetime, at an access point its dot11QAPEDCATableMSDULifetime (IEEE Std
    /// 802.11-2024, 10.23.2.12.1).
    #[optimize(speed)] pub const fn msdu_lifetime(
        &self,
        category: WmmAccessCategory,
    ) -> oer_portable_time_values::Duration {
        *self.msdu_lifetimes.at(category)
    }

    /// Complete record for this access category.
    #[optimize(speed)] pub const fn access_category(self, category: WmmAccessCategory) -> EdcaAcParameters {
        EdcaAcParameters {
            wmm: self.wmm.access_category(category),
            msdu_lifetime: self.msdu_lifetime(category),
        }
    }
}

impl Default for EdcaParameterSet {
    fn default() -> Self {
        Self::WMM_DEFAULT
    }
}
