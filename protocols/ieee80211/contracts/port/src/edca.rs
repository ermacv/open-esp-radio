//! Portable EDCA records of a VIF's access categories. A backend's queues
//! keep their contention window and draw their backoff below the lower-MAC
//! port.

use oer_protocols_ieee80211_wire::extensions::wmm::{WmmAcParameters, WmmParameterSet};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;

use crate::ByCategory;

/// An AC's advertised contention and locally configured MSDU lifetime.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EdcaAcParameters {
    /// Contention, admission-control and TXOP fields advertised on air.
    pub wmm: WmmAcParameters,
    /// Maximum retention from software admission.
    pub msdu_lifetime: oer_portable_values_time::Duration,
}

/// A VIF's complete EDCA table. Lifetimes are local MIB attributes, not
/// fields of the on-air WMM Parameter Element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EdcaParameterSet {
    wmm: WmmParameterSet,
    msdu_lifetimes: ByCategory<oer_portable_values_time::Duration>,
}

impl EdcaParameterSet {
    /// Default and largest standard MSDU retention time (500 TUs).
    // SOURCE: IEEE 802.11-2020 Annex C, dot11EDCATableMSDULifetime.
    pub const DEFAULT_MSDU_LIFETIME: oer_portable_values_time::Duration =
        oer_portable_values_time::Duration::from_micros(500 * 1024);

    /// Non-AP defaults before a BSS is known.
    // SOURCE: IEEE 802.11-2020 9.4.2.28, Table 9-155 (OFDM/ERP/HT/HE).
    pub const STANDARD_DEFAULT: Self = Self::from_wmm(WmmParameterSet::STANDARD_DEFAULT);

    /// A lifetime a category. SupportedEdca validates the whole table
    /// before it can be installed.
    pub const fn new(
        wmm: WmmParameterSet,
        msdu_lifetimes: ByCategory<oer_portable_values_time::Duration>,
    ) -> Self {
        Self {
            wmm,
            msdu_lifetimes,
        }
    }

    /// Convert MIB lifetime values in time units
    /// (`dot11EDCATableMSDULifetime`, IEEE Std 802.11-2020 Annex C) at the
    /// record boundary: an MSDU's age counts on the image's monotonic time
    /// from its software admission.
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
                best_effort: best_effort.span::<oer_portable_values_time::Monotonic>(),
                background: background.span::<oer_portable_values_time::Monotonic>(),
                video: video.span::<oer_portable_values_time::Monotonic>(),
                voice: voice.span::<oer_portable_values_time::Monotonic>(),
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
    pub const fn wmm(self) -> WmmParameterSet {
        self.wmm
    }

    /// The lifetime of an MSDU of this access category.
    pub const fn msdu_lifetime(
        &self,
        category: WmmAccessCategory,
    ) -> oer_portable_values_time::Duration {
        *self.msdu_lifetimes.at(category)
    }

    /// Complete record for this access category.
    pub const fn access_category(self, category: WmmAccessCategory) -> EdcaAcParameters {
        EdcaAcParameters {
            wmm: self.wmm.access_category(category),
            msdu_lifetime: self.msdu_lifetime(category),
        }
    }
}

impl Default for EdcaParameterSet {
    fn default() -> Self {
        Self::STANDARD_DEFAULT
    }
}
