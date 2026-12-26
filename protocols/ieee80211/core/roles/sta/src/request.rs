//! What an application asks of a station's power save.

use core::num::NonZeroU16;

use oer_protocols_ieee80211_wire::management::ListenInterval;

/// Number of beacon intervals an infrastructure AP may buffer traffic for
/// this station after association.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct StationListenInterval(NonZeroU16);

impl StationListenInterval {
    /// Conservative legacy value used by the existing qualified STA path.
    pub const DEFAULT: Self = const { Self(NonZeroU16::new(3).unwrap()) };

    pub const fn new(beacon_intervals: u16) -> Option<Self> {
        match NonZeroU16::new(beacon_intervals) {
            Some(interval) => Some(Self(interval)),
            None => None,
        }
    }

    /// As the Association Request says it.
    pub const fn interval(self) -> ListenInterval {
        ListenInterval::new(self.0.get())
    }
}

impl Default for StationListenInterval {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Station power management for one complete service/reconnect epoch, as
/// the vendor Wi-Fi library offers it.
///
/// Every mode follows the coexistence schedule while another radio shares
/// the air: the station then advertises power save outside its Wi-Fi slices
/// even with [`Self::None`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StationPowerMode {
    /// No power save of its own (`WIFI_PS_NONE`).
    #[default]
    None,
    /// Modem sleep waking for every DTIM (`WIFI_PS_MIN_MODEM`).
    MinModem,
    /// Modem sleep waking at the listen interval (`WIFI_PS_MAX_MODEM`).
    MaxModem(StationListenInterval),
}

impl StationPowerMode {
    /// The listen interval the station advertises in its association.
    pub const fn listen_interval(self) -> StationListenInterval {
        match self {
            Self::None | Self::MinModem => StationListenInterval::DEFAULT,
            Self::MaxModem(listen_interval) => listen_interval,
        }
    }
}
