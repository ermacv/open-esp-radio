//! What the station core decided without delivering it: lost tokens, lost
//! data, dropped RSN input and scan table outcomes; and for a sink that
//! measures, each step of a connect and each frame its scan heard.
//!
//! The station reports each as a [`StaEvent`] to the sink its caller lends a
//! call ([`oer_portable_records_contracts_events`]). It keeps no count of them.

use crate::machine::{BeaconRefusal, MissedBeacon};
use oer_portable_values_power::Dbm;
use oer_protocols_ieee80211_core_datapath::engine::FrameEnd;
use oer_protocols_ieee80211_wire::channel::Channel;

/// One decision of the station core.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaEvent {
    /// The station heard one well-formed beacon or probe response while
    /// scanning.
    ScanBssObserved(ScanOutcome),
    /// The station's step of a connect at `at`, reported at every entry
    /// whether it changed or not: a sink keeps the changes.
    ConnectStep {
        at: oer_portable_time_values::Instant,
        step: ConnectStep,
        /// The channel a scan visits or a join uses.
        channel: Option<Channel>,
    },
    /// A beacon or probe response reached the scan at `at`.
    ScanHeard {
        at: oer_portable_time_values::Instant,
        heard: ScanHeard,
    },
    /// The scan built its probe at `at` and gave it to the engine.
    ScanProbeBuilt {
        at: oer_portable_time_values::Instant,
    },
    /// The scan's probe came to `end` at `at`: delivered is that it went.
    ScanProbeEnded {
        at: oer_portable_time_values::Instant,
        end: FrameEnd,
    },
    /// A beacon in the name of the link's access point, which protects them, was dropped.
    BeaconRefused(BeaconRefusal),
    /// The beacon that a sleeping station woke for did not come, for this reason.
    BeaconMissed(MissedBeacon),
}

/// Where a connect is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectStep {
    /// Not connecting: idle, returning owners, leaving or reporting why not.
    Rest,
    /// A scan visit has yet to ask for its channel. One that asks at once is seen as granted.
    ScanAsk,
    /// The visit's lease is granted; the port moves at its start.
    ScanTune,
    /// The port is on the channel; the receive rules change.
    ScanConfigure,
    /// The visit's probe is owed.
    ScanProbe,
    /// The visit listens until its lease ends.
    ScanListen,
    /// The join asks for its channel.
    JoinAsk,
    /// The join's lease is granted; the port moves at its start.
    JoinTune,
    /// The port is on the channel; the receive rules change.
    JoinConfigure,
    /// Authenticating.
    Authenticate,
    /// Associating.
    Associate,
    /// The association's parameters go to the port and the link starts.
    StartLink,
    /// The WPA2 four-way handshake.
    Handshake,
    /// The link is up.
    Connected,
}

impl ConnectStep {
    /// Every step, each at its discriminant.
    pub const ALL: [Self; 14] = [
        Self::Rest,
        Self::ScanAsk,
        Self::ScanTune,
        Self::ScanConfigure,
        Self::ScanProbe,
        Self::ScanListen,
        Self::JoinAsk,
        Self::JoinTune,
        Self::JoinConfigure,
        Self::Authenticate,
        Self::Associate,
        Self::StartLink,
        Self::Handshake,
        Self::Connected,
    ];
}

/// Which frame a scan heard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanFrame {
    Beacon,
    ProbeResponse,
}

/// Whose a heard frame is: its receiver address is this station's, or
/// another's and the station overheard it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Addressing {
    ToUs,
    Overheard,
}

/// One beacon or probe response a scan heard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScanHeard {
    /// It names the connect's network.
    pub own: bool,
    pub frame: ScanFrame,
    pub addressing: Addressing,
    /// Its received level, when the receiver reported one.
    pub rssi: Option<Dbm>,
}

/// What the scan table did with one beacon or probe response.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanOutcome {
    /// A new BSS took a free record.
    Inserted,
    /// A known BSS's record changed.
    Updated,
    /// A known BSS's record stayed as it was.
    Duplicate,
    /// A new BSS found the table full: the scan result is incomplete.
    Dropped,
}
