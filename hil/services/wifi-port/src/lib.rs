#![no_std]
#![forbid(unsafe_code)]
//! The HIL service of the Wi-Fi port under the data engine: a board that runs both sends frames to
//! others that do, and says what became of each.
//!
//! The boards run one image (`esp32s31-port`), one built as an access point and the others as its
//! stations. The host names the peers to each other and decides.
//!
//! A chain is counted by how its end was found. The MAC's handler counts the ends that it saw; a
//! chain settled after its own end was counted is [`Settled::by_interrupt`], one settled by another
//! look at the port is [`Settled::otherwise`].

use core::num::NonZeroU64;

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The octets of a frame's payload, behind its Ethernet header: its number and a pattern of it.
pub const PAYLOAD: usize = 200;
/// The EtherType of the frames: the local experimental one.
pub const ETHERTYPE: [u8; 2] = [0x88, 0xb5];
/// The Key ID of every group key: one on both sides of a radio that is both.
pub const GROUP_KEY_ID: u8 = 1;
/// The name of an access point's network.
pub const SSID: &[u8] = b"oer-wifi-port";
/// The color of the network of an access point, as its stations of a build with HE know it: their HE PPDUs carry it. An
/// access point's carry zero.
pub const COLOR: u8 = 37;
/// The time units from one beacon of it to the next.
pub const BEACON_UNITS: u16 = 100;
/// The same in microseconds.
pub const BEACON_MICROS: u32 = BEACON_UNITS as u32 * 1_024;
/// The most frames one [`Send`] goes with, so that its answer comes within the console's patience.
pub const MOST_FRAMES: u16 = 2_000;
/// The clients that an access point has places for.
pub const CLIENTS: usize = 4;
/// The most peers a board has: a radio that is both has its own access point besides, which is its
/// peer zero.
pub const PEERS: usize = CLIENTS + 1;

/// The octets of a full frame's: the most that Ethernet carries.
pub const FULL: usize = 1_500;

/// The octets of the payload of frame `number`, `length` of them at the most.
pub fn payload(number: u16, length: usize) -> impl Iterator<Item = u8> {
    let [low, high] = number.to_le_bytes();
    let pattern = (2..=u8::MAX).chain((0..=u8::MAX).cycle());
    let pattern = pattern.map(move |at| at.wrapping_add(low));
    [low, high].into_iter().chain(pattern).take(length)
}

/// Whether `octets` are a whole payload of frame `number`, a short or a full one.
#[must_use]
pub fn is_payload(octets: &[u8], number: u16) -> bool {
    matches!(octets.len(), PAYLOAD | FULL)
        && octets.iter().copied().eq(payload(number, octets.len()))
}

oer_protocols_host_link_wire::messages! {
    endpoint BringUp = "port/bring-up" => BroughtUp;
    topic BroughtUp = "port/brought-up";
    endpoint Join = "port/join" => Joined;
    topic Joined = "port/joined";
    endpoint StartBss = "port/start-bss" => BssStarted;
    topic BssStarted = "port/bss-started";
    endpoint HearGroup = "port/hear-group" => GroupHeard;
    topic GroupHeard = "port/group-heard";
    endpoint SendGroup = "port/send-group" => GroupSent;
    topic GroupSent = "port/group-sent";
    endpoint Probe = "port/probe" => Probed;
    topic Probed = "port/probed";
    endpoint Forge = "port/forge" => Forged;
    topic Forged = "port/forged";
    endpoint Listen = "port/listen" => Listening;
    topic Listening = "port/listening";
    endpoint SetPowerMode = "port/set-power-mode" => PowerModeSet;
    topic PowerModeSet = "port/power-mode-set";
    endpoint Agree = "port/agree" => Agreed;
    topic Agreed = "port/agreed";
    endpoint Renew = "port/renew" => Renewed;
    topic Renewed = "port/renewed";
    endpoint Leave = "port/leave" => Left;
    topic Left = "port/left";
    endpoint EndInterface = "port/end-interface" => InterfaceEnded;
    topic InterfaceEnded = "port/interface-ended";
    endpoint MoveUnder = "port/move-under" => MovedUnder;
    topic MovedUnder = "port/moved-under";
    endpoint Nap = "port/nap" => Napped;
    topic Napped = "port/napped";
    endpoint Send = "port/send" => Sent;
    topic Sent = "port/sent";
    endpoint SetRate = "port/set-rate" => RateSet;
    topic RateSet = "port/rate-set";
    endpoint WatchChannel = "port/watch-channel" => ChannelWatched;
    topic ChannelWatched = "port/channel-watched";
    endpoint Relay = "port/relay" => Relays;
    topic Relays = "port/relays";
    endpoint EndRelay = "port/end-relay" => Relayed;
    topic Relayed = "port/relayed";
    endpoint Take = "port/take" => Taken;
    topic Taken = "port/taken";
    endpoint AskLines = "port/lines" => LinesTaken;
    topic LinesTaken = "port/lines-taken";
    endpoint Move = "port/move" => Moved;
    topic Moved = "port/moved";
    endpoint Stop = "port/stop" => Stopped;
    topic Stopped = "port/stopped";
    endpoint Disturb = "port/disturb" => Disturbed;
    topic Disturbed = "port/disturbed";
    endpoint SendWithoutAnEnd = "port/send-without-an-end" => Sent;
    endpoint WatchMemory = "port/watch-memory" => MemoryWatched;
    topic MemoryWatched = "port/memory-watched";
    endpoint Reinstall = "port/reinstall" => Reinstalled;
    topic Reinstalled = "port/reinstalled";
    endpoint AskStart = "port/start" => Started;
    topic Started = "port/started";
    endpoint End = "port/end" => Ending;
    topic Ending = "port/ending";
}

/// Start the radio: the port and the engine's data over it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct BringUp {}

/// A level of a start, in the order they come up.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Level {
    /// None: the port asked for its stop meanwhile.
    Stopped,
    /// The radio: the PHY and what is under it.
    Radio,
    /// The MAC.
    Mac,
    /// The first channel.
    Channel,
}

/// What a start came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum BroughtUp {
    /// The radio runs.
    Up {
        /// The address of its station, which is up where the build has one.
        station: [u8; 6],
        /// The address of its access point, likewise.
        access_point: [u8; 6],
        /// The octets of the port, in the place where it stays.
        port_octets: u32,
        /// The octets of the engine's room.
        engine_octets: u32,
        /// From the port's start to its confirmation, in microseconds.
        start_micros: u32,
    },
    /// It failed at this level, and the radio is stopped: it may be asked again.
    Failed(Level),
    /// It was not tried.
    Refused(Refusal),
}

/// Link `peer`: a station's access point, or an access point's client `at`. A radio that is both
/// has its access point as peer zero, and its client `n` as peer `n + 1`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Join {
    /// The peer's number.
    pub at: u8,
    /// The other board.
    pub peer: [u8; 6],
    /// How frames go between the two.
    pub protection: Protection,
    /// Whether they name a priority.
    pub traffic: Traffic,
    /// What a station knows its network to ask of its HE PPDUs. An access point's link has none of it.
    pub reserves: Reserves,
}

/// What goes before an HE PPDU of a station.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Reserves {
    /// Nothing that the network asks for.
    #[default]
    Nothing,
    /// An RTS before every one: the network's TXOP Duration RTS Threshold is its least (IEEE Std 802.11-2024, 26.2.1).
    ByRts,
}

/// Whether the data of a link has the QoS Control field.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Traffic {
    /// It has none: every frame goes by the one queue of best effort.
    Plain,
    /// It has: a frame goes by the queue of its priority.
    Qos,
    /// As [`Self::Qos`], and each frame of a station says to its access point that the size of its queue is unknown, as
    /// an HE station's do: bit 4 of the field is up and its second octet 0xff (IEEE Std 802.11-2024, 9.2.4.5.6). An access
    /// point's frames have no such word and go as they would.
    QosOfUnknownQueue,
}

/// What became of a [`Join`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Joined {
    /// The peer is linked, its key written.
    Joined,
    /// It was not.
    Refused(Refusal),
}

/// Start the access point's BSS: its interface receives, and its group is linked, under this key of
/// Key ID [`GROUP_KEY_ID`] when it is sealed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct StartBss {
    /// How the group's frames go.
    pub group: Protection,
}

/// What became of a [`StartBss`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum BssStarted {
    /// The group is linked.
    Started,
    /// It was not.
    Refused(Refusal),
}

/// Install the group key of the station's network, of Key ID [`GROUP_KEY_ID`]. As a controller's,
/// it goes before a frame of the station's: a Probe Request.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct HearGroup {
    /// The key.
    pub key: Key,
}

/// What became of a [`HearGroup`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum GroupHeard {
    /// The key is installed.
    Installed,
    /// The frame behind it did not end within the bound.
    Hung,
    /// It was not.
    Refused(Refusal),
}

/// Send `frames` frames to the access point's group, numbered from `first`. While a client is in power
/// save mode they wait for a beacon.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct SendGroup {
    /// The number of the first.
    pub first: u16,
    /// How many, [`MOST_FRAMES`] at the most.
    pub frames: u16,
    /// How they come one behind another.
    pub pace: Pace,
    /// What goes at the same time.
    pub beside: Option<Beside>,
}

/// Frames that go to a peer at once, one behind another, until those they go beside are written. Their
/// numbers begin at zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Beside {
    /// The peer's number.
    pub to: u8,
    pub category: Category,
}

/// What became of a [`SendGroup`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum GroupSent {
    /// None waits any more; the handler counted so many ends of chains.
    Sent {
        /// The ends.
        ends: u16,
    },
    /// Some waited still at the bound.
    Hung,
    /// Nothing was sent.
    Refused(Refusal),
}

/// Send `frames` Probe Requests of the station's to everybody, for the network [`SSID`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Probe {
    /// How many, [`MOST_FRAMES`] at the most.
    pub frames: u16,
    pub measure: Option<Measure>,
}

/// MEASURE: how a frame goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Goes {
    /// At 6 Mb/s, and nothing answers it.
    Alone,
    /// At 1 Mb/s behind an RTS at 6, from its second address to its first.
    ByRts,
    /// At HT MCS 0 of 40 MHz behind a duplicate RTS.
    ByWideRts,
    /// In an HE PPDU whose signal field is this one's: [`Air::word`].
    ByAir(u32),
}

/// MEASURE: a frame of a [`Cycle`], which the board builds.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Raw {
    /// MEASURE: a [`Raw::Trigger`] to everybody for 242 tones, whose own Duration and whose UL Length are the host's.
    Reserving {
        ap: [u8; 6],
        aid: u16,
        kind: u8,
        micros: u16,
        length: u16,
    },
    /// MEASURE: an HE NDP Announcement of `ap` to `to` for the identifier (IEEE Std 802.11-2024, 9.3.1.19): SU feedback of 20 MHz.
    Announcement {
        ap: [u8; 6],
        to: [u8; 6],
        aid: u16,
    },
    /// A Null, `wide` as a duplicate, whose RTS goes from `from` to `to`: 1 000 octets at 1 Mb/s are 8 ms.
    Reserves {
        from: [u8; 6],
        to: [u8; 6],
        wide: bool,
        after_millis: u8,
    },
    CfEnd {
        of: [u8; 6],
        after_millis: u8,
    },
    /// A BlockAckReq of `of` for nobody, whose Duration is the host's.
    Holds {
        of: [u8; 6],
        to: [u8; 6],
        micros: u16,
        rest_millis: u8,
    },
    /// A Null for nobody in an HE PPDU that reserves by its signal field.
    Air {
        air: Air,
        to: [u8; 6],
        rest_millis: u8,
    },
    /// MEASURE (tasks/772, 19): a QoS Null, or QoS Data of a hundred octets, in HE, whose second octet of the QoS Control is
    /// the host's; `control`, with the place for an HE Control, which the MAC fills. The row is the third address' last octet.
    Status {
        from: [u8; 6],
        to: [u8; 6],
        tid: u8,
        high: u8,
        control: bool,
        data: bool,
        row: u8,
        /// The queue prepared for a Trigger too, with so much waiting, in steps of sixteen octets.
        armed: Option<u16>,
        /// As from an access point: From DS, and the downlink in HE-SIG-A.
        downlink: bool,
        color: u8,
        /// The software's HE Control.
        word: Option<u32>,
    },
    /// A Trigger of the kind (0, Basic; 4, BSRP) of `ap` for the identifier (IEEE Std 802.11ax-2021, 9.3.1.22), as tasks/750 had it.
    Trigger {
        ap: [u8; 6],
        to: [u8; 6],
        aid: u16,
        sense: bool,
        kind: u8,
        /// The unit of the user field and how many of its size from it on are for whoever comes.
        units: Option<(u8, u8)>,
        /// How strong the answer is to come: less 110 in dBm, and 127 the most there is.
        target: u8,
        after_millis: u8,
    },
    /// MEASURE (tasks/772, 3): a Trigger to everybody that says how long the answer is, how it goes and what may go in it.
    Asks {
        ap: [u8; 6],
        kind: u8,
        /// UL Length: a multiple of three and one.
        length: u16,
        mcs: u8,
        /// The TID Aggregation Limit, and the preferred category by its ACI.
        limit: u8,
        prefers: u8,
        after_millis: u8,
    },
    /// The answer to an HE TB PPDU, from its access point: an Ack, or a BlockAck of sixty-four frames from this one on.
    Acks {
        to: [u8; 6],
        ap: [u8; 6],
        first: Option<u16>,
        tid: u8,
    },
}

impl Raw {
    pub fn octets(&self) -> heapless::Vec<u8, 72> {
        let mut octets = heapless::Vec::new();
        let mut put = |more: &[u8]| {
            let _fits = octets.extend_from_slice(more);
        };
        match self {
            Self::Reserving {
                ap,
                aid,
                kind,
                micros,
                length,
            } => {
                let common = u64::from(*kind)
                    | u64::from(*length) << 4
                    | 1 << 20
                    | 40 << 28
                    | 1 << 36
                    | 0x1ff << 54;
                let user = u64::from(*aid) | 61 << 13 | 60 << 32;
                let [low, high] = micros.to_le_bytes();
                let [a, b, c, d, e, ..] = user.to_le_bytes();
                put(&[0x24, 0, low, high]);
                put(&[0xff; 6]);
                put(ap);
                put(&common.to_le_bytes());
                put(&[a, b, c, d, e]);
                if *kind == 0 {
                    put(&[1 << 2]);
                }
                put(&[0xff; 16]);
            }
            Self::Announcement { ap, to, aid } => {
                put(&[0x54, 0, 0, 0]);
                put(to);
                put(ap);
                put(&[0x02]);
                put(&(*aid as u32 | 0x0820_0000).to_le_bytes());
            }
            Self::Reserves { from, to, .. } => {
                put(&[0x48, 0, 0, 0]);
                put(to);
                put(from);
                put(to);
                put(&[0, 0]);
            }
            Self::Air { to, .. } => {
                put(&[0x48, 0, 0, 0]);
                put(to);
                put(to);
                put(to);
                put(&[0, 0]);
            }
            Self::Holds { of, to, micros, .. } => {
                let [low, high] = micros.to_le_bytes();
                put(&[0x84, 0, low, high]);
                put(to);
                put(of);
                put(&[4, 0, 0, 0]);
            }
            Self::CfEnd { of, .. } => {
                put(&[0xe4, 0, 0, 0]);
                put(&[0xff; 6]);
                put(of);
            }
            Self::Status {
                from,
                to,
                tid,
                high,
                control,
                data,
                row,
                downlink,
                ..
            } => {
                put(&[
                    if *data { 0x88 } else { 0xc8 },
                    if *downlink { 2 } else { 1 } | (*control as u8) << 7,
                    0,
                    0,
                ]);
                put(to);
                put(from);
                put(&[0x02, 0x6f, 0x65, 0x72, 0x01, *row]);
                put(&[0, 0, *tid, *high]);
            }
            Self::Asks {
                ap,
                kind,
                length,
                mcs,
                limit,
                prefers,
                ..
            } => {
                let common = u64::from(*kind)
                    | u64::from(*length) << 4
                    | 1 << 20
                    | 40 << 28
                    | 1 << 36
                    | 0x1ff << 54;
                let user =
                    u64::from(Cycle::AID) | 61 << 13 | u64::from(*mcs & 15) << 21 | 127 << 32;
                let [a, b, c, d, e, ..] = user.to_le_bytes();
                put(&[0x24, 0, 0, 0]);
                put(&[0xff; 6]);
                put(ap);
                put(&common.to_le_bytes());
                put(&[a, b, c, d, e]);
                if *kind == 0 {
                    put(&[(*limit & 7) << 2 | (*prefers & 3) << 6]);
                }
                put(&[0xff; 16]);
            }
            Self::Acks { to, ap, first, tid } => match first {
                None => {
                    put(&[0xd4, 0, 0, 0]);
                    put(to);
                }
                Some(first) => {
                    put(&[0x94, 0, 0, 0]);
                    put(to);
                    put(ap);
                    put(&[4, *tid << 4]);
                    put(&(first << 4).to_le_bytes());
                    put(&[0xff; 8]);
                }
            },
            Self::Trigger {
                ap,
                to,
                aid,
                sense,
                kind,
                units,
                target,
                ..
            } => {
                // An NFRP, 7: 34 for an answer of 52 us behind L-SIG, two 4x HE-LTF at 3.2 us, and a user field that
                // names the first identifier of eighteen (IEEE Std 802.11-2024, 9.3.1.22.9, 27.3.18).
                let feedback = *kind == 7;
                let (length, training) = if feedback {
                    (34_u64, 2 << 20 | 1 << 23)
                } else {
                    (244, 1 << 20)
                };
                let common = u64::from(*kind)
                    | length << 4
                    | u64::from(*sense) << 17
                    | training
                    // The access point's power: 20 dBm.
                    | 40 << 28
                    | if feedback { 0 } else { 1 << 36 }
                    | 0x1ff << 54;
                let unit = match (feedback, units) {
                    (true, _) => 0,
                    (false, None) => 61 << 13,
                    // The spatial streams' six bits say of a random unit how many there are, less one.
                    (false, Some((unit, many))) => {
                        u64::from(*unit) << 13 | u64::from(many.saturating_sub(1)) << 26
                    }
                };
                let [a, b, c, d, e, ..] =
                    (u64::from(*aid) | unit | u64::from(*target & 127) << 32).to_le_bytes();
                put(&[0x24, 0, 0, 0]);
                put(to);
                put(ap);
                put(&common.to_le_bytes());
                put(&[a, b, c, d, e]);
                if *kind == 0 {
                    put(&[1 << 2]);
                }
                put(&[0xff; 16]);
            }
        }
        octets
    }

    /// The zeroes behind the octets, how it goes, and how long after the end of the one before.
    pub const fn goes(&self) -> (u16, Goes, u32) {
        match self {
            Self::Announcement { .. } => (0, Goes::Alone, 4_000),
            Self::Reserving { .. } => (0, Goes::Alone, 2_000),
            Self::Reserves {
                wide: true,
                after_millis,
                ..
            } => (1_476, Goes::ByWideRts, *after_millis as u32 * 1_000),
            Self::Reserves {
                wide: false,
                after_millis,
                ..
            } => (976, Goes::ByRts, *after_millis as u32 * 1_000),
            Self::Holds { rest_millis, .. } => (0, Goes::Alone, *rest_millis as u32 * 1_000),
            Self::CfEnd { after_millis, .. } => (0, Goes::Alone, *after_millis as u32 * 1_000),
            Self::Air {
                air, rest_millis, ..
            } => (
                // Of 1 538 octets with the FCS where it is to break.
                1_510,
                Goes::ByAir(air.word()),
                *rest_millis as u32 * 1_000,
            ),
            Self::Status {
                control,
                data,
                downlink,
                color,
                ..
            } => (
                if *data { 100 } else { 0 },
                Goes::ByAir(
                    127 | (*color as u32) << 8
                        | 1 << 15
                        | (*control as u32) << 18
                        | (*downlink as u32) << 19,
                ),
                1_000,
            ),
            Self::Trigger { after_millis, .. } | Self::Asks { after_millis, .. } => {
                (0, Goes::Alone, *after_millis as u32 * 1_000)
            }
            Self::Acks { .. } => (0, Goes::Alone, 0),
        }
    }
}

/// MEASURE (tasks/772, 23): what an HE PPDU says in its signal field.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Air {
    pub color: u8,
    /// The field as it stands: 127 tells no duration; an even one is its half by 8 us, an odd one 512 us and its half by 128.
    pub txop: u8,
    /// The frame comes broken behind its whole signal field, for the PPDU's length counts the padding that ends with it
    /// (HW_WIFIMAC_S_MPDU_BY_ITS_PADDED_LENGTH_BREAKS_20261231): what the frame says stays unread.
    pub unread: bool,
    /// Whether HE_DEFAULT_CONTROL.HE_USE_SOFTWARE_TXOP is set first.
    pub software: bool,
}

impl Air {
    /// The word of the probe: TXOP in 6:0, the color in 13:8, LDPC in 14, and 15 set.
    pub const fn word(self) -> u32 {
        self.txop as u32 & 0x7f
            | (self.color as u32 & 0x3f) << 8
            | (self.unread as u32) << 17
            | (self.software as u32) << 16
            | 1 << 15
    }
}

/// MEASURE: whose address.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Who {
    Stranger,
    Member,
    Nobody,
    Ap,
    /// The board that answers.
    Third,
}

/// MEASURE: a reservation, a CF-End and a Trigger, each where it is named, so many times.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Cycle {
    /// From whom to whom, and whether as a duplicate of 40 MHz.
    pub reserves: Option<(Who, Who, bool)>,
    pub ended_by: Option<Who>,
    pub end_after_millis: u8,
    /// The reservations by a signal field, ahead of the CF-End, the first of them so long behind the cycle before.
    pub airs: [Option<Air>; 2],
    pub rest_millis: u8,
    /// The reservations by a frame's Duration, from whom and for how many microseconds, the first behind the rest.
    pub holds: [Option<(Who, u16)>; 2],
    /// The Trigger, where there is one: whether it asks for carrier sense.
    pub trigger: Option<bool>,
    pub after_millis: u8,
    pub times: u8,
}

impl Cycle {
    /// The identifier of the station that is asked.
    pub const AID: u16 = 0x123;
    /// The access point's address, which no board has.
    pub const AP: [u8; 6] = [0x02, 0x6f, 0x65, 0x72, 0x00, 0x74];

    const fn address(who: Who, third: [u8; 6]) -> [u8; 6] {
        match who {
            Who::Stranger => [0x02, 0x6f, 0x65, 0x72, 0x00, 0x71],
            Who::Member => [0x02, 0x6f, 0x65, 0x72, 0x00, 0x72],
            Who::Nobody => [0x02, 0x6f, 0x65, 0x72, 0x00, 0x73],
            Who::Ap => Self::AP,
            Who::Third => third,
        }
    }

    /// Its frame `at` of three, where the board that answers is `third`.
    pub const fn frame(&self, at: u8, third: [u8; 6]) -> Option<Raw> {
        match at {
            0 => match self.reserves {
                Some((from, to, wide)) => Some(Raw::Reserves {
                    from: Self::address(from, third),
                    to: Self::address(to, third),
                    wide,
                    after_millis: self.after_millis,
                }),
                None => None,
            },
            1 | 2 => {
                let [first, second] = self.airs;
                let (air, rest_millis) = if at == 1 {
                    (first, self.rest_millis)
                } else {
                    (second, 0)
                };
                match air {
                    Some(air) => Some(Raw::Air {
                        air,
                        // MEASURE: the color 63 goes to the board that answers, which tells what came.
                        to: Self::address(
                            if air.color == 63 {
                                Who::Third
                            } else {
                                Who::Nobody
                            },
                            third,
                        ),
                        rest_millis,
                    }),
                    None => None,
                }
            }
            3 | 4 => {
                let [first, second] = self.holds;
                let (hold, rest_millis) = if at == 3 {
                    (first, self.rest_millis)
                } else {
                    (second, 0)
                };
                match hold {
                    Some((of, micros)) => Some(Raw::Holds {
                        of: Self::address(of, third),
                        to: Self::address(Who::Nobody, third),
                        micros,
                        rest_millis,
                    }),
                    None => None,
                }
            }
            5 => match self.ended_by {
                Some(of) => Some(Raw::CfEnd {
                    of: Self::address(of, third),
                    after_millis: self.end_after_millis,
                }),
                None => None,
            },
            _ => match self.trigger {
                Some(sense) => Some(Raw::Trigger {
                    ap: Self::AP,
                    to: [0xff; 6],
                    aid: Self::AID,
                    sense,
                    kind: 0,
                    units: None,
                    target: 60,
                    after_millis: self.after_millis,
                }),
                None => None,
            },
        }
    }
}

/// MEASURE: what a [`Probe`] is in place of its Probe Requests.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Measure {
    /// How many of its frames ended is the answer.
    Cycle(Cycle),
    /// The frame, so many times: those that ended in 7:0, those of them that were acknowledged in 15:8.
    Frames(Raw, u8),
    /// MEASURE (tasks/772, 3): the Trigger and what goes behind its answer, so many times.
    Uplink(Raw, Option<Raw>, u8),
    /// The counts, behind an HE association of this identifier where one is named.
    Count(Option<u16>),
}

/// What the station's interface receives from now on.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Listen {
    pub to: Hears,
}

/// Whose frames a station's rule asks for.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Hears {
    /// The beacons and the Probe Responses of every network, as in a scan, and no more.
    Others,
    /// Its access point's network, once it is linked, with its data open.
    Network,
    /// Both.
    Both,
}

/// What became of a [`Listen`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Listening {
    /// The rule holds.
    Listens,
    /// It stands as it was.
    Refused(Refusal),
}

/// Tell the station's access point which power management mode it is in. It listens in either.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct SetPowerMode {
    pub mode: PowerMode,
}

/// The power management mode of a station (IEEE Std 802.11-2024, 11.2.3.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum PowerMode {
    Active,
    PowerSave,
}

/// What became of a [`SetPowerMode`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum PowerModeSet {
    /// The access point acknowledged it.
    Told,
    /// It did not, within the frame's time.
    Untold,
    Refused(Refusal),
}

/// What became of a [`Probe`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Probed {
    /// So many went.
    Sent(u16),
    /// Nothing was sent.
    Refused(Refusal),
    /// MEASURE: the Triggers taken, the answers, their QoS Nulls, the answers withheld.
    Counts([u16; 4]),
}

/// Send `frames` Data frames of 802.11 to the access point `to` straight one behind another, each from another address, which
/// nobody has ([`forged`]). The board's station need not be linked, and nothing that answers is told.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Forge {
    pub to: [u8; 6],
    pub body: Body,
    /// The number of the first address.
    pub first: u16,
    /// How many, [`MOST_FRAMES`] at the most.
    pub frames: u16,
}

/// Whether a forged frame says that it is sealed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Body {
    Open,
    /// With a CCMP header and the octets of a MIC that no key made.
    Sealed,
}

/// The address of number `number` that nobody has: a locally administered one.
#[must_use]
pub const fn forged(number: u16) -> [u8; 6] {
    let [high, low] = number.to_be_bytes();
    [0x02, 0xf0, 0x12, 0x9e, high, low]
}

/// What became of a [`Forge`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Forged {
    /// So many went.
    Sent(u16),
    /// Nothing was sent.
    Refused(Refusal),
}

/// Begin an agreement on blocks of frames with peer `at`, whose link has QoS: the board asks for it
/// by an ADDBA Request, and its frames of the category go in aggregates once the peer has granted it.
/// An access point's BSS has to run. A board grants one agreement a link.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Agree {
    /// The peer's number.
    pub at: u8,
    /// Whose frames.
    pub category: Category,
}

/// What became of an [`Agree`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Agreed {
    /// The agreement runs, with a window of so many frames.
    Agreed {
        /// The frames.
        window: u16,
    },
    /// The peer answered that it takes none.
    Declined,
    /// The request or its answer did not come within the bound.
    Hung,
    /// Nothing was asked.
    Refused(Refusal),
}

/// Put another key in the place of peer `at`'s.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Renew {
    /// The peer's number.
    pub at: u8,
    /// The key.
    pub key: Key,
}

/// What became of a [`Renew`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Renewed {
    /// The key was written.
    Renewed,
    /// It was not.
    Refused(Refusal),
}

/// Send `frames` frames to peer `at`, numbered from `first`, and end its link while a chain of them
/// is on the air. The interface's reception ends with the last link.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Leave {
    /// The peer's number.
    pub at: u8,
    /// The number of the first frame.
    pub first: u16,
    /// How many, [`MOST_FRAMES`] at the most: half of them, rounded down, settle before
    /// the link ends.
    pub frames: u16,
}

/// What became of a [`Leave`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Left {
    /// The link ended.
    Left {
        /// The chains that had settled.
        settled: Settled,
        /// The frames of the chain that was on the air.
        on_the_air: u32,
    },
    /// Half of the frames did not settle within the bound: what did. The link stands.
    Hung(Settled),
    /// The port asked for its stop. The link stands.
    NeedsStop(Settled),
    /// It did not.
    Refused(Refusal),
}

/// How frames go between the two boards.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Protection {
    /// Open.
    Open,
    /// Under this pairwise CCMP-128 key.
    Sealed(Key),
}

/// The scenario's keys, which every board holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Key {
    /// The first.
    First,
    /// The one after it.
    Second,
    /// A group's.
    Third,
    /// Another group's.
    Fourth,
}

/// How the frames of a [`Send`] follow each other.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Pace {
    /// As soon as the port takes the next.
    #[default]
    AtOnce,
    /// The next is there so many microseconds behind the time of the last, however late that was
    /// taken.
    Every {
        /// The microseconds.
        micros: u16,
    },
}

/// The access category that a frame asks for, by its priority; a link without QoS has best effort's
/// alone.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Category {
    /// Best effort.
    #[default]
    BestEffort,
    /// Background.
    Background,
    /// Video.
    Video,
    /// Voice.
    Voice,
}

/// One of a radio's interfaces.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Interface {
    /// Its station.
    Station,
    /// Its access point.
    AccessPoint,
}

/// End one interface whole while the radio goes on, by its controller's command: every link of it with
/// its keys, its receive rule, and an access point's BSS with its clock. Meanwhile the board sends
/// `frames` frames to `beside`, a peer of the other interface: half of them, rounded down, settle
/// before the command, and the rest behind it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct EndInterface {
    /// The interface.
    pub of: Interface,
    /// The number of the other interface's peer.
    pub beside: u8,
    /// The number of the first frame.
    pub first: u16,
    /// How many, [`MOST_FRAMES`] at the most.
    pub frames: u16,
}

/// What became of an [`EndInterface`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum InterfaceEnded {
    /// The interface is empty, and every frame to the other's peer settled.
    Ended {
        /// The chains of those frames.
        settled: Settled,
        /// From the command to its end, in microseconds.
        micros: u32,
    },
    /// The interface did not end within the bound, or not every frame settled.
    Hung,
    /// Nothing was ended.
    Refused(Refusal),
}

/// Send `frames` frames to peer `to`, numbered from `first`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Send {
    /// The peer's number.
    pub to: u8,
    /// The number of the first.
    pub first: u16,
    /// How many, [`MOST_FRAMES`] at the most.
    pub frames: u16,
    /// How long each is.
    pub long: Long,
    /// How they follow each other.
    pub pace: Pace,
    /// Their category.
    pub category: Category,
}

/// How long the payload of a frame is.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Long {
    /// [`PAYLOAD`] octets.
    Short,
    /// [`FULL`] octets.
    Full,
}

impl Long {
    /// The octets of it.
    #[must_use]
    pub const fn octets(self) -> usize {
        match self {
            Self::Short => PAYLOAD,
            Self::Full => FULL,
        }
    }
}

/// How the chains of one [`Send`] settled: a frame each, but for those that are counted as
/// aggregates.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Settled {
    /// The handler had counted the chain's end.
    pub by_interrupt: u16,
    /// It had not.
    pub otherwise: u16,
    /// The peer acknowledged the frame.
    pub acknowledged: u16,
    /// It did not, or the chain ended some other way.
    pub unanswered: u16,
    /// Another queue of the board took its slot: it was not sent.
    pub collided: u16,
    /// The port took it back as it waited for the air: none of the chains above, for no end came.
    pub withdrawn: u16,
    /// The frames that the engine told as lost, the unanswered among them.
    pub lost: u16,
    /// The chains that were aggregates. Their frames that a BlockAck named are among the
    /// acknowledged.
    pub aggregates: u16,
    /// The most frames that one of them had.
    pub longest: u16,
    /// What became of the chains that were made ready behind another.
    pub next: Next,
}

/// The chains of one [`Send`] that were made ready behind the one on the air. Each that did not go cost
/// its making and was made anew. Those of which nothing else is told were taken back by a change of
/// what they were made of.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Next {
    /// They were ready.
    pub ready: u16,
    /// They went, before the settlement of the one ahead.
    pub went: u16,
    /// A frame of the one ahead was not acknowledged.
    pub missed: u16,
    /// The one ahead had no answer, or did not go.
    pub unanswered: u16,
    /// Something went before them, or they might not go then.
    pub held: u16,
}

/// What became of a [`Send`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Sent {
    /// Every frame went and settled.
    Sent(Settled),
    /// Not every frame settled within the bound: what did.
    Hung(Settled),
    /// The port asked for its stop.
    NeedsStop(Settled),
    /// Nothing was sent.
    Refused(Refusal),
}

/// The rate of a board's data frames.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Rate {
    /// OFDM at 24 Mb/s: each boot's.
    #[default]
    Ofdm24M,
    /// HT with the long guard interval.
    Ht {
        /// The MCS, 0 to 7.
        mcs: u8,
        /// How wide, where the channel is so.
        width: Width,
    },
    /// DSSS at 1 Mb/s, the slowest: a frame of [`PAYLOAD`] octets takes 2 ms.
    Dsss1M,
    /// HE SU, 20 MHz wide, one stream by BCC. Refused by a build without HE.
    He {
        /// The HE-MCS, 0 to 9.
        mcs: u8,
        /// Its guard interval, with the HE-LTF that goes with it.
        guard: HeGuard,
        carriers: HeCarriers,
    },
}

/// On how many subcarriers each bit of HE goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum HeCarriers {
    Single,
    /// Dual carrier modulation, which HE-MCS 0, 1, 3 and 4 have. Refused at another.
    Dual,
}

/// The guard intervals of HE that a station of ours takes, each with its HE-LTF.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum HeGuard {
    /// 2x HE-LTF, 0.8 us.
    Ltf2xNs800,
    /// 2x HE-LTF, 1.6 us.
    Ltf2xNs1600,
    /// 4x HE-LTF, 3.2 us.
    Ltf4xNs3200,
}

/// How wide a channel or a frame is.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Width {
    /// 20 MHz.
    Mhz20,
    /// 40 MHz, of a channel the second half below the first.
    Mhz40,
}

/// Send the data frames from now on at `rate`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct SetRate {
    /// The rate.
    pub rate: Rate,
}

/// What became of a [`SetRate`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum RateSet {
    /// It is the rate.
    Set,
    /// It is not.
    Refused(Refusal),
}

/// Count how long the radio's channel is busy, in windows of `micros` each.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct WatchChannel {
    /// A window's length.
    pub micros: u32,
}

/// The windows of a [`WatchChannel`].
pub const WINDOWS: usize = 16;

/// What the channel was.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum ChannelWatched {
    /// Of each window, how long it was and how long of it the channel was busy, in microseconds.
    Watched([Window; WINDOWS]),
    /// The radio is down.
    Refused(Refusal),
}

/// A window of a watched channel, in microseconds.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Window {
    /// From its first reading to its last.
    pub lasted: u32,
    /// How long of it the primary channel was busy.
    pub busy: u32,
}

/// Forward the frames of peer zero to peer one and those of peer one to peer zero, each copied behind a
/// new Ethernet header: this board's access point as its source. Until
/// [`EndRelay`] they are the counts' of [`Relayed`] alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Relay {
    /// By which queues.
    pub over: Queues,
}

/// The queues of a [`Relay`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Queues {
    /// Best effort's for both peers, each frame sent once.
    One,
    /// Voice's to peer zero and video's to peer one, each frame sent up to [`ATTEMPTS`] times: two
    /// chains that wait at once come to the air in one slot, since an access point's contention for
    /// both is one and this board draws no backoff.
    Two,
}

/// The attempts of a frame that goes by one of [`Queues::Two`].
pub const ATTEMPTS: u8 = 7;

/// What became of a [`Relay`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Relays {
    /// It forwards.
    Relays,
    /// It does not.
    Refused(Refusal),
}

/// Forward no more once what came has gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct EndRelay {}

/// The frames of one peer that were forwarded to the other.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Forwarded {
    /// The frames that came.
    pub came: u16,
    /// Of them, those that went on, each copied into a buffer that the engine lent for it.
    pub copied: u16,
    /// Those that found no place to wait in.
    pub dropped: u16,
    /// The most that waited at once.
    pub deepest: u16,
}

/// What came of the forwarding.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Relayed {
    /// Nothing waits any more.
    Ended {
        /// The frames of peer zero, and those of peer one.
        of: [Forwarded; 2],
        /// The chains of both ways, a frame each.
        settled: Settled,
    },
    /// Some waited still at the bound.
    Hung,
    /// It was not asked for, or the radio is down.
    Refused(Refusal),
}

/// Take what the lines of the log cost the data's task, which begins anew.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskLines {}

/// The cycles of some calls, each whole, with what interrupted it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Cost {
    pub times: u32,
    pub least: u32,
    pub most: u32,
    /// The sum of them.
    pub all: u32,
}

/// What a line cost its writer, the data's task at a pass with work, by what came of it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Lines {
    /// One without a value, queued. It is the first of its pass, so its code is the coldest.
    pub bare: Cost,
    /// One with a number of 32 bits, queued.
    pub number: Cost,
    /// One with a word, queued.
    pub word: Cost,
    /// One that found no room.
    pub lost: Cost,
    /// One that its lane does not let through.
    pub not_asked: Cost,
    /// A read of the clock that each line but the last kind makes, alone.
    pub clock: Cost,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum LinesTaken {
    Taken(Lines),
    Refused(Refusal),
}

/// Take the counts of what was received, which begin anew.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Take {}

/// What the engine gave of one peer since the counts were taken last.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct FromPeer {
    /// Its frames, each octet as it was sent.
    pub whole: u16,
    /// Its frames with another header or payload.
    pub mismatched: u16,
    /// The number of the first whole frame, and that of the last.
    pub first: Option<u16>,
    pub last: Option<u16>,
    /// The whole frames whose number is not above the last one's.
    pub behind: u16,
}

impl FromPeer {
    /// A whole frame of the number `number` came.
    pub fn came(&mut self, number: u16) {
        self.whole = self.whole.saturating_add(1);
        if self.last.is_some_and(|last| number <= last) {
            self.behind = self.behind.saturating_add(1);
        }
        if self.first.is_none() {
            self.first = Some(number);
        }
        self.last = Some(number);
    }
}

/// The least and the most of `seen` and `value`.
fn widened<T: Copy + Ord>(seen: Option<(T, T)>, value: T) -> (T, T) {
    match seen {
        None => (value, value),
        Some((least, most)) => (least.min(value), most.max(value)),
    }
}

/// The beacons of one network, by their Timestamps.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Beacons {
    /// How many came.
    pub heard: u16,
    /// Those whose Timestamp was above the last one's.
    pub risen: u16,
    /// The first one's Timestamp, in microseconds, and the last one's.
    pub stamps: Option<(u64, u64)>,
    /// How far behind the time that it was due at each one's Timestamp was, in microseconds: the least
    /// and the most, and the sum of all. An access point's clock begins with a beacon due.
    pub late: Option<(u32, u32)>,
    pub late_sum: u32,
    /// How many were late by less than one millisecond, by one to two, and so on; the last of all that
    /// were later.
    pub late_by: [u16; 12],
    /// The least and the most signal over the noise that the port said of one, in dB.
    pub over_noise: Option<(i8, i8)>,
    /// The least and the most rate that it said of one, in kb/s.
    pub kbps: Option<(u32, u32)>,
    /// Those of whose rate it said nothing.
    pub untold: u16,
}

impl Beacons {
    /// None came.
    pub const NONE: Self = Self {
        heard: 0,
        risen: 0,
        stamps: None,
        late: None,
        late_sum: 0,
        late_by: [0; 12],
        over_noise: None,
        kbps: None,
        untold: 0,
    };

    /// One came, stamped `micros`, `over` dB over the noise, at `kbps` as the port says.
    pub fn heard(&mut self, micros: u64, over: i8, kbps: Option<u32>) {
        self.over_noise = Some(widened(self.over_noise, over));
        match kbps {
            Some(kbps) => self.kbps = Some(widened(self.kbps, kbps)),
            None => self.untold = self.untold.saturating_add(1),
        }
        self.heard = self.heard.saturating_add(1);
        // Less than the interval, so it fits.
        let late = micros % const { NonZeroU64::new(BEACON_MICROS as u64).unwrap() };
        let late = u32::try_from(late).unwrap_or(u32::MAX);
        self.late = Some(widened(self.late, late));
        self.late_sum = self.late_sum.saturating_add(late);
        // The place of its millisecond, or the last one.
        let whole = usize::try_from(late / 1_000).unwrap_or(usize::MAX);
        let last = const { Self::NONE.late_by.len() - 1 };
        if let Some(count) = self.late_by.get_mut(whole.min(last)) {
            *count = count.saturating_add(1);
        }
        self.stamps = Some(match self.stamps {
            None => (micros, micros),
            Some((first, last)) => {
                if micros > last {
                    self.risen = self.risen.saturating_add(1);
                }
                (first, micros)
            }
        });
    }
}

/// What was received since the counts were taken last.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Received {
    /// Of each peer, by its number.
    pub from: [FromPeer; PEERS],
    /// To the group, of the station's access point.
    pub group: FromPeer,
    /// The Probe Responses of the network [`SSID`] that the station's interface was given.
    pub probe_responses: u16,
    /// The beacons of that network that it was given.
    pub beacons: Beacons,
    /// The frames that the engine lent, which were read where the hardware wrote them.
    pub lent: u16,
    /// Those that it gave to be copied.
    pub copied: u16,
    /// The data frames that it refused as an earlier key's.
    pub earlier_key: u16,
    /// Those that it refused for another reason.
    pub refused: u16,
    /// The chains that the port took back in the run, whenever it was asked last.
    pub taken_back: TakenBack,
    /// Whether the port asks for its stop.
    pub needs_stop: bool,
}

/// What became of a [`Take`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Taken {
    /// The counts.
    Taken(Received),
    /// The radio is not up.
    Refused(Refusal),
}

/// Stop the radio: the next [`BringUp`] starts it again.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Stop {}

/// Who had the radio stopped.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum StoppedBy {
    /// This [`Stop`].
    Host,
    /// The port, before it: the hardware did what it must not, or the session asked. Until a [`Stop`] was
    /// answered with this, everything else is refused ([`Refusal::StoppedItself`]).
    Port,
}

/// What a stop came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Stopped {
    /// The radio is stopped.
    Stopped {
        /// Whether every buffer and every unit was home behind it.
        home: bool,
        /// The services of the ring in the run.
        services: u32,
        /// Whether the ring's walk ended with an anomaly.
        anomaly: bool,
        by: StoppedBy,
    },
    /// It was not up.
    Refused(Refusal),
}

/// Move the running radio to another channel: the gate shut behind the chain on the air, the port's
/// retune, the gate open there.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Move {
    /// The channel of the 2.4 GHz band.
    pub to: u8,
    /// How wide it is there.
    pub width: Width,
    /// For whom.
    pub stay: Stay,
}

/// For whom the radio moves.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Stay {
    /// For good: all that runs goes on there.
    Home,
    /// For the station alone, which comes back: the data rests, what waits keeps its place.
    Away,
    /// Back from there: the data goes on.
    Back,
}

/// What a move came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Moved {
    /// The radio runs on the channel.
    Moved {
        /// From the request to the shut gate, in microseconds.
        shut_micros: u32,
        /// From the retune's request to the open gate: the MAC is silent for most of it.
        tuned_micros: u32,
    },
    /// The chain on the air did not end within the bound: the gate closes still.
    Hung,
    /// The retune failed: the radio takes a stop alone.
    Failed,
    /// Nothing was done.
    Refused(Refusal),
}

/// Leave the channel and come back again and again, each time while half of the frames of a round wait
/// or are on the air, and send the rest behind the return.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct MoveUnder {
    /// The peer's number.
    pub to: u8,
    /// The number of the first frame.
    pub first: u16,
    /// The frames of a round.
    pub frames: u16,
    /// The rounds.
    pub rounds: u8,
    /// The channel that the radio goes to.
    pub away: u8,
    /// Its own, to which it comes back.
    pub home: u8,
    /// What the application does meanwhile: it holds its level for so many microseconds at a stretch, and rests
    /// as long behind each. Zero: nothing.
    pub computes_micros: u32,
}

/// How long something took each time, in microseconds.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Span {
    pub times: u32,
    pub least: u32,
    pub most: u32,
    pub all: u32,
}

impl Span {
    /// Of none yet.
    pub const NONE: Self = Self {
        times: 0,
        least: u32::MAX,
        most: 0,
        all: 0,
    };

    /// With one more, of `micros`.
    #[must_use]
    pub const fn and(self, micros: u32) -> Self {
        Self {
            times: self.times.saturating_add(1),
            least: if micros < self.least {
                micros
            } else {
                self.least
            },
            most: if micros > self.most {
                micros
            } else {
                self.most
            },
            all: self.all.saturating_add(micros),
        }
    }
}

/// Be away for a while again and again, each time from behind a beacon of the access point's until ahead of a later one,
/// and send a few frames behind each return. The station is linked and hears its network.
///
/// The image has to be built with `naps`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Nap {
    /// The peer's number.
    pub to: u8,
    /// The number of the first frame.
    pub first: u16,
    /// The frames behind each return.
    pub frames: u16,
    pub turns: u16,
    /// From one beacon that is heard to the next, in beacon intervals.
    pub beats: u8,
    /// So long before that one is due the way back begins, in microseconds.
    pub lead_micros: u32,
    pub away: Away,
    /// As in [`MoveUnder`].
    pub computes_micros: u32,
}

/// What a nap does to the radio.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Away {
    /// Nothing: it runs on. What the others are compared with.
    Runs,
    /// The gate is shut and the MAC quiet, as for a retune, and RF stays open.
    Quiet,
    /// The same, and RF is closed and woken.
    Closed,
}

/// What the naps of a [`Nap`] showed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Naps {
    pub turns: u16,
    /// The frames behind every return.
    pub settled: Settled,
    /// The returns behind which no frame was answered.
    pub unheard: u16,
    /// The beacons that were waited for and came within [`NAP_WAITS_MICROS`] of their time.
    pub heard: u16,
    /// Those that did not.
    pub missed: u16,
    /// Of those, the ones beside a tracking pass of the PHY's.
    pub missed_at_a_pass: u16,
    /// The passes of the PHY's tracking.
    pub passes: u32,
    /// From a beacon's time to its being read.
    pub behind: Span,
    /// From the word to leave to the shut gate.
    pub shuts: Span,
    /// From the quiet MAC to closed RF, the way to the session's task in it.
    pub closes: Span,
    /// How long RF was closed.
    pub rested: Span,
    /// From the instant at which the way back was to begin to its beginning in the session's task.
    pub late: Span,
    /// The waking of RF alone.
    pub wakes: Span,
    /// From the instant at which the way back was to begin to the open gate.
    pub back: Span,
    /// The entries of the MAC's handler while RF was closed, and the events that it found then.
    pub raised: u32,
    pub raised_bits: u32,
}

impl Naps {
    /// Of none yet.
    #[must_use]
    pub fn none() -> Self {
        Self {
            turns: 0,
            settled: Settled::default(),
            unheard: 0,
            heard: 0,
            missed: 0,
            missed_at_a_pass: 0,
            passes: 0,
            behind: Span::NONE,
            shuts: Span::NONE,
            closes: Span::NONE,
            rested: Span::NONE,
            late: Span::NONE,
            wakes: Span::NONE,
            back: Span::NONE,
            raised: 0,
            raised_bits: 0,
        }
    }
}

/// How long behind its time a beacon is waited for.
pub const NAP_WAITS_MICROS: u32 = 25_000;

/// What became of a [`Nap`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Napped {
    /// Every turn ended.
    Napped(Naps),
    /// This turn did not: what came before it.
    Hung(Naps),
    Refused(Refusal),
}

/// What became of a [`MoveUnder`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum MovedUnder {
    /// Every round ended.
    Moved {
        /// The frames of all the rounds.
        settled: Settled,
        /// The longest that a gate took to shut over them, in microseconds.
        shut_micros: u32,
        /// The tunings, each from the shut gate to the open one, where the radio hears nobody.
        deaf: Span,
        /// The rounds in which no frame was answered: each behind a tuning that nobody heard.
        unheard: u16,
        /// What the port took back in the run before the air.
        taken_back: TakenBack,
    },
    /// A frame did not settle, or a move did not end, within the bound.
    Hung,
    /// Nothing was done, or no more than some rounds.
    Refused(Refusal),
}

/// How often the port took a chain back in the run, by its cause, and the RTS errors without a name.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct TakenBack {
    /// Its queue's timeout edge.
    pub timed_out: u32,
    /// Its bound, no edge having come.
    pub edge_missed: u32,
    /// The closing gate.
    pub gate_closed: u32,
    /// The chains that an RTS error without a name ended.
    pub rts_unnamed: u32,
}

/// Write the word of the running MAC by which a chain goes or ends, `CCA_CONTROL`. It stays so until another such write or the
/// MAC's reset.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Disturb {
    pub by: Disturbance,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Disturbance {
    /// `FORCE` is 3: no chain finds the channel free, until the port takes one back, whose sequence ends with 0 in it.
    Held,
    /// `FORCE` is 0, as the port writes it at its start.
    Free,
    /// 2 in bits 15:14: a chain that is on the air has no end, and one that is not finds no free channel.
    NoEnd,
    /// 0 in them, as at the port's start.
    Ends,
}

/// Send as [`Send`] does, and do [`Disturbance::NoEnd`] once half of the frames settled, when the next chain is on the air.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct SendWithoutAnEnd {
    /// The peer's number.
    pub to: u8,
    /// How many, [`MOST_FRAMES`] at the most.
    pub frames: u16,
}

/// What became of a [`Disturb`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Disturbed {
    /// The word, before and behind.
    Written { before: u32, behind: u32 },
    /// The radio is down.
    Refused(Refusal),
}

/// Fill the frames' buffers of a radio at rest with a pattern and look whether anything writes to them or to the two
/// descriptor tables, for a second.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct WatchMemory {
    pub look: Looks,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Looks {
    /// At what the hardware writes.
    AtItself,
    /// The probe writes one word itself before the first look: it is to be counted.
    AtOneSpoiled,
}

/// How many looks a [`WatchMemory`] takes: at once, and 1, 20 and 1 000 ms behind the pattern.
pub const LOOKS: usize = 4;

/// What a [`WatchMemory`] saw.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum MemoryWatched {
    Watched {
        /// The words that were looked at.
        words: u32,
        /// Those that were otherwise than they had been left, at each look.
        changed: [u32; LOOKS],
    },
    /// The radio is up, or stopped by itself and nobody asked yet.
    Refused(Refusal),
}

/// Release the stopped radio's installation and make the next one over the same memory: the next
/// [`BringUp`] starts it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Reinstall {}

/// What a reinstallation came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Reinstalled {
    /// The installation was released.
    Released {
        /// The installations released since the boot, this one among them.
        released: u32,
    },
    /// The radio is up.
    Refused(Refusal),
}

/// Ask how this start found the radio.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskStart {}

/// The modem's clocks as the program found them, before anything of its own touched the radio.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Started {
    /// `HP_SYS_CLKRST.MODEM_CONF`: the modem's source and its reset.
    pub modem_conf: u32,
    /// `MODEM_SYSCON.CLK_CONF1`: the gates of the MAC and the baseband; none where the modem's bus
    /// is closed, and nothing behind it was read.
    pub clk_conf1: Option<u32>,
}

/// End the program in the middle of a stream: the answer goes behind so many whole frames more, and
/// the program ends right behind it, its radio running. A stream that ends before that leaves the
/// board waiting for a frame, and no request is answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct End {
    /// How.
    pub way: Way,
    /// The frames.
    pub behind: u16,
}

/// How a program ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Way {
    /// It restarts the chip.
    Restart,
    /// By a CPU exception: an instruction that is none.
    Trapped,
    /// By the same in the data's level: as the engine hands the network the next frame that the port took.
    TrappedInTheLevel,
}

/// The probe's functions that [`Way::TrappedInTheLevel`] is told to have been in, from the inner one out: the
/// one that traps, and the network's end that the engine called.
pub const TRAPS_IN: [&str; 2] = ["trap_in_the_level", "took_a_frame"];

/// What became of an [`End`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Ending {
    /// The frames came, and the program ends.
    Ends,
    /// It goes on.
    Refused(Refusal),
}

/// Why a request was answered without acting.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Refusal {
    /// The port asked for its stop and the radio stopped: a [`Stop`] tells of it first ([`StoppedBy::Port`]).
    StoppedItself,
    /// The radio is not up.
    NotUp,
    /// It is up already.
    AlreadyUp,
    /// A step failed: the next boot tries again.
    StepFailed,
    /// The address is no station's.
    Address,
    /// The board has no peer of that number.
    Peer,
    /// The build has no interface of that role.
    Role,
    /// The access point has no group.
    NoGroup,
    /// The peer is linked already.
    Linked,
    /// The peer is not linked.
    NotLinked,
    /// The peer has no key to renew.
    NoKey,
    /// The last key's write waits still.
    KeyWaits,
    /// No frame, or more than [`MOST_FRAMES`].
    Frames,
    /// The domain does not permit the channel, or the radio has none of that number.
    Channel,
    /// The data does not let the radio leave so.
    Stays,
    /// There is no such rate.
    Rate,
}

oer_protocols_host_link_device::service! {
    /// The requests: the data's level answers each.
    pub enum Request (observer = Observer, commands = Command) {
        BringUp(BringUp) => command bring_up,
        Join(Join) => command join,
        StartBss(StartBss) => command start_bss,
        HearGroup(HearGroup) => command hear_group,
        SendGroup(SendGroup) => command send_group,
        Probe(Probe) => command probe,
        Forge(Forge) => command forge,
        Listen(Listen) => command listen,
        SetPowerMode(SetPowerMode) => command set_power_mode,
        Agree(Agree) => command agree,
        Renew(Renew) => command renew,
        Leave(Leave) => command leave,
        EndInterface(EndInterface) => command end_interface,
        MoveUnder(MoveUnder) => command move_under,
        Nap(Nap) => command nap,
        Send(Send) => command send,
        SetRate(SetRate) => command set_rate,
        WatchChannel(WatchChannel) => command watch_channel,
        Relay(Relay) => command relay,
        EndRelay(EndRelay) => command end_relay,
        Take(Take) => command take,
        AskLines(AskLines) => command ask_lines,
        Move(Move) => command move_radio,
        Stop(Stop) => command stop,
        Disturb(Disturb) => command disturb,
        SendWithoutAnEnd(SendWithoutAnEnd) => command send_without_an_end,
        WatchMemory(WatchMemory) => command watch_memory,
        Reinstall(Reinstall) => command reinstall,
        AskStart(AskStart) => observe ask_start,
        End(End) => command end,
    }
}

#[cfg(test)]
mod tests;
