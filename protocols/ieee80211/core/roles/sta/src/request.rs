//! What an application asks of a station's power save.

use core::num::NonZeroU16;

use oer_portable_time_values::Duration;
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

    /// So many beacon intervals.
    pub const fn get(self) -> u16 {
        self.0.get()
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

/// Whether a connected station's radio sleeps between beacons. It has no default.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerSave {
    /// It hears all the time.
    Awake,
    Sleeps(Sleeps),
}

/// How a station's radio sleeps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sleeps {
    pub wakes: Wakes,
    /// How long before a beacon's target time the radio's way back begins. **It is the promise that the way is over by
    /// then**, whatever else the program does: the radio's session is a task of the application's level, and no stretch of
    /// another task's there may last longer than this leaves. A way that took longer is counted
    /// ([`MissedBeacon::Late`](crate::machine::MissedBeacon::Late)).
    pub ahead: Duration,
    pub times: SleepTimes,
}

/// For which beacons a sleeping station wakes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wakes {
    /// For each DTIM, behind which the frames to the group come: none of them is lost, for as long as the program keeps
    /// [`Sleeps::ahead`].
    EachDtim,
    /// Once a listen interval, the one that the station says as it associates (`StaConfig::listen_interval`), rounded down to
    /// a DTIM where one lies within it. Frames to the group may be lost.
    EachListenInterval,
}

/// The times of the sleep's protocol.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SleepTimes {
    /// How long the link has no data before the station says that it sleeps.
    pub active: Duration,
    /// How long it hears yet behind the acknowledgement of that word: what the access point had on its way comes then.
    pub lingers: Duration,
    /// How long a beacon is waited for behind its target time.
    pub window: Duration,
    /// How long the frames to the group behind a DTIM are waited for, where none says that it is the last.
    pub group: Duration,
}

impl SleepTimes {
    /// The vendor's.
    ///
    /// SOURCE(esp32s31): `g_pm_cfg` of the pinned `libpp.a[pm.o]`: `window` is its word at 20, `active` at 32, `lingers` at
    /// 36 and `group` at 72.
    pub const DEFAULT: Self = Self {
        active: Duration::from_millis(50),
        lingers: Duration::from_millis(5),
        window: Duration::from_millis(25),
        group: Duration::from_millis(15),
    };
}

/// How long a station that wakes to send hears before it does, for a frame whose beginning it slept through
/// (`NAVSyncDelay`): no time at all.
///
/// IEEE Std 802.11-2024, 11.2.3.2 and 11.8.8.1, ask for the delay that MLME-JOIN.request names, and zero is one of its values
/// (6.5.4.2.2). What it costs is a collision with such a frame, which the contention repeats.
pub const NAV_SYNC_DELAY: Duration = Duration::ZERO;
