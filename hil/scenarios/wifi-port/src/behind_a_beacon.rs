//! What an access point sends behind its beacon while a client is in power save mode: the frames of its group
//! first, by the ear of the stand's router.

use std::time::Duration;

use oer_hil_host_air::{Fcs, Records, Refusal, radiotap};
use oer_hil_host_harness::{Case, Cx, Failure, Group, Need, Operation};
use oer_hil_services_wifi_port::{
    Beside, Category, GroupSent, Join, Pace, PowerMode, PowerModeSet, Protection, SendGroup,
    SetPowerMode, Traffic,
};
use oer_lab_records::{
    claims::spectrum::{self, Emits},
    readiness::ROUTER,
    router::{CAPTURE_OCTETS, CaptureReport, CaptureWidth, RouterOperation},
};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::{
    channel::{ChannelWidth, Ghz2_4Channel},
    frame::{AddressFields, FrameType, ManagementSubtype},
};

use crate::{AP, STATIONS, STEP, boot, check, join, keep, start, start_bss};

/// The boards' channel, by their image.
const CHANNEL: Ghz2_4Channel = match Ghz2_4Channel::new(crate::HOME, ChannelWidth::Mhz20) {
    Ok(channel) => channel,
    Err(_) => panic!("the boards' channel is one of 2.4 GHz"),
};
/// How long the router may take to listen, and to end (`oer-lab-capture`, `monitor`).
const READY: Duration = Duration::from_secs(30);
const END: Duration = Duration::from_secs(40);

/// The one case. It leases the router, whose radio listens for the boards alone.
pub(crate) const CASES: Group = Group::for_role(
    AP,
    &["access-point"],
    &[Case {
        name: "group-behind-a-beacon",
        run: group_behind_a_beacon,
    }],
)
.leasing(&[
    Need::Exclusive(ROUTER),
    Need::Air {
        channel: CHANNEL,
        need: spectrum::Need::Strict,
        emits: Emits::Normal,
    },
]);

/// The frames to the group of a round. The image's every second beacon is a DTIM beacon with a window of two, so
/// they go behind some twenty of them; and the rounds of a row.
const FRAMES: u16 = 40;
const ROUNDS: u16 = 2;
/// They come faster than they go: two wait at each such beacon.
const PACE: Pace = Pace::Every { micros: 51_200 };
/// The beacons at the least behind which the ear has to hear one of them.
const HEARD: usize = 30;
/// The frames to a client that may go before the group's behind one beacon: the chain that the MAC held already when
/// the beacon was laid. The channel was busy as it fell due, both waited, and the MAC knows no order of the two. What is
/// published behind the beacon waits for the group's.
const HELD: u32 = 1;
/// What goes beside them: nothing, frames of the category that a beacon goes in, and frames of best effort.
const ROWS: [(&str, Option<Category>); 3] = [
    ("nothing", None),
    ("voice", Some(Category::Voice)),
    ("best-effort", Some(Category::BestEffort)),
];

/// What the ear heard of the access point behind one beacon, until the next one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
struct Behind {
    /// The octets of the beacon.
    beacon: usize,
    /// From the beacon's time to that of the first frame to the group, in microseconds.
    group: Option<u64>,
    /// The frames to a client that began between the two, or behind the beacon when no frame to the group came.
    between: u32,
    /// From the beacon's time to that of the first of them.
    first: Option<u64>,
}

/// What the capture `file` holds of the access point `bssid`, a beacon at a time.
fn behind(file: &[u8], bssid: Eui48) -> Result<Vec<Behind>, Refusal> {
    let mut all: Vec<Behind> = Vec::new();
    let mut began = Duration::ZERO;
    for record in Records::new(file)? {
        let record = record?;
        let Some(received) = radiotap::read(record.octets) else {
            continue;
        };
        let Ok(fields) = AddressFields::parse(received.frame) else {
            continue;
        };
        let (Some(at), true) = (received.at, received.fcs != Fcs::Failed) else {
            continue;
        };
        if fields.transmitter() != Some(bssid) {
            continue;
        }
        let control = fields.control();
        let since = |began| u64::try_from(at.saturating_sub(began).as_micros()).unwrap_or(u64::MAX);
        match control.kind() {
            FrameType::Management if control.management_subtype() == ManagementSubtype::Beacon => {
                began = at;
                all.push(Behind {
                    beacon: received.frame.len(),
                    ..Behind::default()
                });
            }
            FrameType::Data => {
                let Some(last) = all.last_mut() else {
                    continue;
                };
                match (fields.receiver() == Eui48::BROADCAST, last.group) {
                    (true, None) => last.group = Some(since(began)),
                    (false, None) => {
                        last.between = last.between.saturating_add(1);
                        last.first.get_or_insert(since(began));
                    }
                    (_, Some(_)) => {}
                }
            }
            _ => {}
        }
    }
    Ok(all)
}

/// `b` and `c` are clients; `c` says that it is in power save mode, so the group's frames wait for a beacon.
fn group_behind_a_beacon(cx: &mut Cx<'_>) -> Result<(), Failure> {
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    start_bss(cx, AP, Protection::Open)?;
    for (at, station) in (0..).zip(STATIONS) {
        let peer = start(cx, station)?.station;
        for (role, at, peer) in [(AP, at, peer), (station, 0, ap)] {
            let link = Join {
                at,
                peer,
                protection: Protection::Open,
                traffic: Traffic::Qos,
            };
            join(cx, role, link)?;
        }
    }
    let [_, sleeper] = STATIONS;
    let mode = PowerMode::PowerSave;
    let set = cx.device(sleeper)?.call(SetPowerMode { mode }, STEP)?;
    check(
        set == PowerModeSet::Told,
        format!("{sleeper}: power save mode: {set:?}"),
    )?;
    let mut wrong = Vec::new();
    for (name, category) in ROWS {
        let listening = cx.operate(
            &format!("behind-{name}.pcap"),
            Operation::Router {
                request: RouterOperation::MonitorCapture {
                    channel: CHANNEL.primary(),
                    width: CaptureWidth::Ht20,
                    octets: CAPTURE_OCTETS,
                },
            },
        )?;
        listening.ready(READY)?;
        let mut sent = Vec::new();
        for round in 0..ROUNDS {
            let send = SendGroup {
                first: round.saturating_mul(FRAMES),
                frames: FRAMES,
                pace: PACE,
                beside: category.map(|category| Beside { to: 0, category }),
            };
            sent.push(cx.device(AP)?.call(send, STEP)?);
        }
        let given = listening.end(END)?;
        keep(cx, AP, &format!("behind/{name}/sent"), &sent);
        let report = serde_json::from_value::<CaptureReport>(given.result)
            .map_err(|error| Failure::Incomplete(format!("the capture's report: {error}")))?;
        let file = std::fs::read(&given.file)
            .map_err(|error| Failure::Incomplete(format!("{}: {error}", given.file.display())))?;
        let heard = behind(&file, Eui48::new(ap))
            .map_err(|error| Failure::Incomplete(format!("the capture: {error}")))?;
        keep(cx, "router", &format!("behind/{name}/heard"), &heard);
        check(
            sent.iter()
                .all(|sent| matches!(sent, GroupSent::Sent { .. })),
            format!("{name}: {AP} sent {sent:?}"),
        )?;
        let groups: Vec<_> = heard.iter().filter(|one| one.group.is_some()).collect();
        if groups.len() < HEARD {
            return Err(Failure::Incomplete(format!(
                "{name}: the ear heard {} frames to the group behind a beacon, its kernel dropped {}",
                groups.len(),
                report.counts.dropped
            )));
        }
        let passed = groups.iter().filter(|one| one.between > 0).count();
        keep(cx, "router", &format!("behind/{name}/passed"), &passed);
        let most = groups.iter().map(|one| one.between).max().unwrap_or(0);
        if most > HELD {
            wrong.push(format!(
                "{name}: behind one beacon {most} frames to a client went before the group's"
            ));
        }
    }
    check(wrong.is_empty(), wrong.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AP: [u8; 6] = [0x32, 0, 0, 0, 0, 1];
    const CLIENT: [u8; 6] = [0x02, 0, 0, 0, 0, 2];
    const BEACON: u8 = 0x80;
    const DATA: u8 = 0x08;

    /// A capture of frames, each at its microseconds, of its kind, from one to another.
    fn capture(frames: &[(u64, u8, [u8; 6], [u8; 6])]) -> Vec<u8> {
        let mut file = Vec::new();
        for word in [0xa1b2_c3d4_u32, 0x0004_0002, 0, 0, 0xffff, 127] {
            file.extend(word.to_le_bytes());
        }
        for (at, kind, from, to) in frames {
            let mut octets = vec![0, 0, 16, 0, 1, 0, 0, 0];
            octets.extend(at.to_le_bytes());
            octets.extend([*kind, 0, 0, 0]);
            octets.extend(to.iter().chain(from).chain(from));
            octets.extend([0; 14]);
            let length = u32::try_from(octets.len()).expect("a short frame");
            for word in [0, 0, length, length] {
                file.extend(word.to_le_bytes());
            }
            file.extend(octets);
        }
        file
    }

    /// The first frame to the group is timed from its beacon; a client's before it is counted, one behind it
    /// is not; another network's frames say nothing.
    #[test]
    fn a_beacon_has_what_went_between_it_and_the_first_frame_to_its_group() {
        let all = [0xff; 6];
        let file = capture(&[
            (5, DATA, AP, CLIENT),
            (1_000, BEACON, AP, all),
            (1_100, DATA, CLIENT, all),
            (1_200, DATA, AP, CLIENT),
            (1_450, DATA, AP, all),
            (1_900, DATA, AP, all),
            (2_000, DATA, AP, CLIENT),
            (5_000, BEACON, CLIENT, all),
            (9_000, BEACON, AP, all),
            (9_300, DATA, AP, CLIENT),
            (9_700, DATA, AP, CLIENT),
        ]);
        let told: Vec<_> = behind(&file, Eui48::new(AP))
            .expect("a capture")
            .iter()
            .map(|one| (one.group, one.between, one.first))
            .collect();
        assert_eq!(told, [(Some(450), 1, Some(200)), (None, 2, Some(300))]);
    }
}
