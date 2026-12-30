//! The HIL radio pair: two ESP32-S31 boards, the receiver
//! (`esp32s31-rx-ring`) and the sender (`esp32s31-case-c-sender`). The host
//! tells each its peer's station address, which the other's bring-up
//! answered. Every step is a request the device answers; the cases and the
//! verdict are this program's.
//!
//! Each boot's snapshots (before and after the bring-up) and the receive
//! counters at each window's end are kept as measurements, so that
//! `radio-pair-compare` prints the words a deaf boot and a hearing boot of
//! the same image differ in.
#![forbid(unsafe_code)]

use std::{
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use oer_hil_host_harness::{Case, Cx, Failure, Role, Scenario, check};
use oer_hil_services_radio_pair::{
    self as service, BringUp, BroughtUp, Counters, Expect, Expecting, HandOver, HandedOver,
    PhyRecord, PhySearches, ReceiveCounters, ReceiverRequest, Record, RegistrationWaits, Round,
    SenderRequest, Sent, SnapshotCold, SnapshotPage, SnapshotUp, Stall, Stood, Stop, Stopped,
    Target, Targeted, Turn, TurnKind, Turned, TurnedRf, Window, Windowed,
};
use oer_protocols_host_link_wire::{Service as _, Whole};

const RECEIVER: &str = "receiver";
const SENDER: &str = "sender";

const ROLES: &[Role] = &[
    Role::new(RECEIVER, "esp32s31-rx-ring", &[ReceiverRequest::KEYS]),
    Role::new(SENDER, "esp32s31-case-c-sender", &[SenderRequest::KEYS]),
];

const SCENARIO: Scenario = Scenario::with_roles("radio-pair", ROLES).using_air_exclusively();

const CASES: [Case; 18] = [
    Case {
        name: "cold-snapshots",
        run: cold_snapshots,
    },
    // Before the bring-up: the radio level's timer alone.
    Case {
        name: "level-wait",
        run: level_wait::level_wait,
    },
    // Before the bring-up: the radio level's task ended, retired and started
    // again; the rest of the scenario runs on its last start.
    Case {
        name: "level-restart",
        run: level_restart::level_restart,
    },
    Case {
        name: "bring-up",
        run: bring_up,
    },
    Case {
        name: "peer",
        run: peer,
    },
    // The radio up and the sender silent: the hand-over alone.
    Case {
        name: "hand-over",
        run: hand_over,
    },
    Case {
        name: "case-c",
        run: case_c,
    },
    Case {
        name: "stop",
        run: stop,
    },
    // Last: they boot both boards afresh.
    Case {
        name: "first-frame",
        run: first_frame::first_frame,
    },
    Case {
        name: "keyed",
        run: keyed::keyed,
    },
    Case {
        name: "silent",
        run: silent::silent,
    },
    Case {
        name: "ring-full",
        run: ring_full::ring_full,
    },
    Case {
        name: "move",
        run: move_channel::move_channel,
    },
    Case {
        name: "tracked",
        run: tracked::tracked,
    },
    Case {
        name: "take-down",
        run: take_down::take_down,
    },
    // After a take-down: the radio level's task ended with its ring's parts
    // and started again, then the radio brought up.
    Case {
        name: "level-restart-after-take-down",
        run: take_down::level_restart_after_take_down,
    },
    Case {
        name: "warm-reset",
        run: take_down::warm_reset,
    },
    // The MAC's transmit queues one by one: last, a queue may hang the MAC.
    Case {
        name: "queues",
        run: queues::queues,
    },
];

/// The cases for the receiver built with `small-ring`: its ring of six.
const SMALL_RING: [Case; 3] = [
    Case {
        name: "whole-list",
        run: whole_list::whole_list,
    },
    Case {
        name: "whole-list-thirty",
        run: whole_list::whole_list_thirty,
    },
    Case {
        name: "whole-list-through",
        run: whole_list::whole_list_through,
    },
];

/// The cases of the decided geometry, the receiver built with
/// `buffers-1664`: the figures and the streams.
const DECIDED: [Case; 19] = [
    Case {
        name: "top-rate",
        run: figures::top_rate_figures,
    },
    Case {
        name: "top-rate-stalled",
        run: figures::top_rate_stalled,
    },
    Case {
        name: "handler-entries",
        run: figures::handler_entries,
    },
    Case {
        name: "group-silence",
        run: figures::group_silence,
    },
    // The sender's frames through the data plane.
    Case {
        name: "stream-loads",
        run: stream::loads,
    },
    Case {
        name: "stream-short",
        run: stream::short,
    },
    Case {
        name: "stream-txop",
        run: stream::txop,
    },
    Case {
        name: "stream-wrap",
        run: stream::wrap,
    },
    Case {
        name: "stream-entries",
        run: stream::entries,
    },
    Case {
        name: "window-by-request",
        run: stream::by_request,
    },
    Case {
        name: "stream-copy",
        run: stream::copy,
    },
    // HE's: the first asks whether a board receives the other's HE SU PPDUs.
    Case {
        name: "stream-behind",
        run: stream::behind,
    },
    Case {
        name: "stream-carried",
        run: stream::carried,
    },
    Case {
        name: "stream-he-singles",
        run: stream::he_singles,
    },
    Case {
        name: "stream-he",
        run: stream::he_aggregated,
    },
    Case {
        name: "stream-he-protected",
        run: stream::he_protected,
    },
    Case {
        name: "stream-he-fields",
        run: stream::he_fields,
    },
    Case {
        name: "stream-he-rts",
        run: stream::he_rts,
    },
    Case {
        name: "stream-he-time",
        run: stream::he_time,
    },
];

/// The case of the sender built with `buffers-64`, beside a receiver of the
/// decided geometry.
const COUNT: [Case; 1] = [Case {
    name: "stream-he-count",
    run: stream::he_count,
}];

/// The case of both boards built for a channel of 40 MHz (`ht40`).
const HT40: [Case; 1] = [Case {
    name: "stream-short-ht40",
    run: stream::short_ht40,
}];

/// The streams that the stand's router hears, each for the build of its like without an ear.
const HEARD: [Case; 1] = [Case {
    name: "heard-short",
    run: heard::short,
}];
const HEARD_HT40: [Case; 1] = [Case {
    name: "heard-short-ht40",
    run: heard::short_ht40,
}];

/// One step that answers at once.
pub(crate) const STEP: Duration = Duration::from_secs(5);
/// The bring-up: the PHY's registration and calibration, the MAC's cold
/// start, the channel.
const BRING_UP: Duration = Duration::from_secs(30);
/// Case C's rounds: enough for the sender to outlast the receiver's
/// schedule, at the round's counted length, with half again as margin.
/// Evaluated at build time: an overflow does not build.
const ROUNDS: u32 = RECEIVER_SCHEDULE_MS * 1_000 / 2 * 3 / COUNTED_ROUND_MICROS;
/// How long the rounds may take: three times the receiver's schedule, which
/// the rounds outlast by the margin at the counted round.
const ROUNDS_TIMEOUT: Duration = Duration::from_millis(3 * RECEIVER_SCHEDULE_MS as u64);
/// The length of one of case C's rounds the count takes, in microseconds.
/// It is below the observed average (`evidence/468`: 10 000 rounds in
/// 78.08 s with 7 708 ACK timeouts; `evidence/477`: 74.91 s with 6 558),
/// not the fastest round: a timeout costs about 2.75 ms, so a round with
/// none takes about 5.7 ms. At that length the 16 435 rounds last about
/// 93.7 s against the receiver's schedule of 76.7 s, which the margin
/// covers.
const COUNTED_ROUND_MICROS: u32 = 7_000;
/// What a turn takes beside its two windows: its stop, the next run's start,
/// RF's close and wake, the request's way (the stand run of `evidence/477`:
/// 453 ms a turn for 400 ms of windows) and the words read after it, a request a
/// page.
const TURN_OVERHEAD_MS: u32 = 120;
/// The receiver's schedule after the rounds' post, in milliseconds: R1 and
/// R2's window, R3's stall and window, and R4's and R7's turns.
const RECEIVER_SCHEDULE_MS: u32 =
    WINDOW_MS + STALL_MS + EXIT_MS + (TURNS + POWER_TURNS) * (2 * TURN_MS + TURN_OVERHEAD_MS);

/// The receiver's windows.
const WINDOW_MS: u32 = 2_000;
const STALL_MS: u32 = 100;
/// R0's window before the rounds.
const DRAIN_MS: u32 = 100;
const EXIT_MS: u32 = 1_000;
const TURNS: u32 = 50;
const TURN_MS: u32 = 200;
/// The pass thresholds.
const R1_UNITS: u32 = 1_000;
const R2_CHAINS: u32 = 200;
const R3_UNITS: u32 = 100;
const R4_UNITS: u32 = 50;
/// The receiver's buffers (`esp32s31-rx-ring`): its ring's and its spares.
const BUFFERS: u8 = 32;
/// Case C's long cases: 700 and 1 500 octets (`case_c::Case::tag`).
const LONG_TAGS: [u32; 2] = [5, 6];

/// R7's turns of power, each with RF woken: as many as R4's, for a slow drift.
const POWER_TURNS: u32 = 100;

/// The readings of `of` that differ from `against`'s at the same item and
/// index, each with the other's.
fn differ(of: &[service::Reading], against: &[service::Reading]) -> Vec<serde_json::Value> {
    of.iter()
        .filter_map(|reading| {
            let other = against
                .iter()
                .find(|other| other.item == reading.item && other.index == reading.index);
            (other.map(|other| other.value) != Some(reading.value))
                .then(|| serde_json::json!({ "reading": reading, "against": other }))
        })
        .collect()
}

/// The receiver's power and clock words at each point, kept, and
/// compared: the last power-down against the cold
/// snapshot, and the last power-up against the bring-up's powered words.
/// Each turn's words against its kind's first are the turns' own verdict.
fn power_words(cx: &mut Cx<'_>) -> Result<(), Failure> {
    use service::PowerPoint;
    let cold = snapshot(cx, RECEIVER, Snapshot::Cold)?;
    let at = |cx: &mut Cx<'_>, which, name| {
        let words = snapshot(cx, RECEIVER, Snapshot::Power(which))?;
        keep(cx, RECEIVER, name, &words);
        Ok::<_, Failure>(words)
    };
    let powered = at(cx, PowerPoint::BroughtPowered, "power-brought")?;
    let _woken = at(cx, PowerPoint::Woken, "power-woken")?;
    let last_down = at(cx, PowerPoint::LastDown, "r7-last-down")?;
    let last_up = at(cx, PowerPoint::LastUp, "r7-last-up")?;
    keep(
        cx,
        RECEIVER,
        "r7-down-against-cold",
        &differ(&last_down, &cold),
    );
    keep(
        cx,
        RECEIVER,
        "r7-up-against-powered",
        &differ(&last_up, &powered),
    );
    Ok(())
}

/// The addresses the bring-up gave, which the later cases use.
#[derive(Clone, Copy)]
struct Addresses {
    receiver: [u8; 6],
    sender: [u8; 6],
}

static ADDRESSES: Mutex<Option<Addresses>> = Mutex::new(None);

/// The receiver's cold snapshot of the run's first boot, which the
/// `take-down` case keeps its image beside: a true cold one only when the
/// run began after a power cycle.
static FIRST_COLD: Mutex<Option<Vec<service::Reading>>> = Mutex::new(None);

mod figures;
mod first_frame;
mod heard;
mod keyed;
mod level_restart;
mod level_wait;
mod move_channel;
mod queues;
mod restore_fields;
mod ring_full;
mod silent;
mod stream;
mod take_down;
mod tracked;
mod whole_list;

/// The case of the receiver built with `restore-fields`: the restore
/// slot's fields at each point of two boots.
const RESTORE: [Case; 1] = [Case {
    name: "restore-fields",
    run: restore_fields::restore_fields,
}];

/// The scenario's cases by the build they are for.
const GROUPS: [oer_hil_host_harness::Group; 8] = [
    oer_hil_host_harness::Group::for_role(RECEIVER, &[], &CASES)
        .behind(&[("take-down", "cold-snapshots"), ("peer", "bring-up")]),
    oer_hil_host_harness::Group::for_role(RECEIVER, &["small-ring"], &SMALL_RING),
    oer_hil_host_harness::Group::for_role(RECEIVER, &["buffers-1664"], &DECIDED),
    oer_hil_host_harness::Group::for_role(RECEIVER, &["buffers-1664", "ht40"], &HT40),
    oer_hil_host_harness::Group::for_role(RECEIVER, &["buffers-1664"], &HEARD)
        .leasing(&heard::NEEDS),
    oer_hil_host_harness::Group::for_role(RECEIVER, &["buffers-1664", "ht40"], &HEARD_HT40)
        .leasing(&heard::NEEDS_HT40),
    oer_hil_host_harness::Group::for_role(SENDER, &["buffers-64"], &COUNT),
    oer_hil_host_harness::Group::for_role(RECEIVER, &["restore-fields"], &RESTORE),
];

fn main() -> oer_hil_host_harness::Main {
    oer_hil_host_harness::main(&SCENARIO, &GROUPS)
}

/// Which snapshot of a boot.
#[derive(Clone, Copy)]
enum Snapshot {
    /// Before the bring-up.
    Cold,
    /// After it.
    Up,
    /// The receiver's power and clock words at a point.
    Power(service::PowerPoint),
}

/// `role`'s whole `snapshot`, page by page.
fn snapshot(
    cx: &mut Cx<'_>,
    role: &str,
    snapshot: Snapshot,
) -> Result<Vec<service::Reading>, Failure> {
    let device = cx.device(role)?;
    let mut readings = Vec::new();
    let mut next = 0_u8;
    loop {
        let answer = match snapshot {
            Snapshot::Cold => device.call(SnapshotCold { page: next }, STEP)?,
            Snapshot::Up => device.call(SnapshotUp { page: next }, STEP)?,
            Snapshot::Power(which) => {
                device.call(service::PowerWords { which, page: next }, STEP)?
            }
        };
        match answer {
            SnapshotPage::Readings {
                page,
                pages,
                readings: these,
            } => {
                check(
                    page == next,
                    format!("{role}: page {next} answered as {page}"),
                )?;
                readings.extend(these);
                next = next.saturating_add(1);
                if next >= pages {
                    return Ok(readings);
                }
            }
            SnapshotPage::Refused(refusal) => {
                return Err(Failure::Fail(format!(
                    "{role}: snapshot page {next} refused: {refusal:?}"
                )));
            }
        }
    }
}

/// Keep `value` as the measurement `name` of `role`.
pub(crate) fn keep(cx: &mut Cx<'_>, role: &str, name: &str, value: &impl serde::Serialize) {
    let value = serde_json::to_value(value)
        .unwrap_or_else(|error| serde_json::Value::String(format!("not serialized: {error}")));
    cx.measure(format!("{role}/{name}"), value);
}

fn counters(cx: &mut Cx<'_>, role: &str, name: &str) -> Result<(), Failure> {
    let counted = cx.device(role)?.call(ReceiveCounters, STEP)?;
    if let Counters::Refused(refusal) = &counted {
        return Err(Failure::Fail(format!(
            "{role}: counters refused: {refusal:?}"
        )));
    }
    keep(cx, role, name, &counted);
    Ok(())
}

/// What the previous run left: each board's snapshot before its bring-up.
fn cold_snapshots(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut changed = Vec::new();
    for role in [RECEIVER, SENDER] {
        let readings = snapshot(cx, role, Snapshot::Cold)?;
        keep(cx, role, "snapshot-cold", &readings);
        changed.extend(
            console_not_as_reset(&readings)
                .into_iter()
                .map(|word| format!("{role}: {word}")),
        );
        if role == RECEIVER {
            *FIRST_COLD.lock().unwrap_or_else(PoisonError::into_inner) = Some(readings);
        }
    }
    if changed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(format!(
            "the console's words as received are not their reset values: {}",
            changed.join("; ")
        )))
    }
}

/// What the console runs on as the ROM and the bootloader hand it over: the program had not to
/// set its block up, and the 160 MHz reference, whose gate the bootstrap opens, has its reset value in
/// the model.
/// SOURCE: HW_S31_CONSOLE_WORDS_AS_RECEIVED_20261129.
const CONSOLE_AS_RECEIVED: [(service::Item, u32); 2] = [
    (service::Item::ConsoleKept, 1),
    (service::Item::HpSysClkrstRef160mCtrl0, 0x102),
];

/// The console's words in `readings` that are not as received, each with
/// what it read: none when both hold their values.
pub(crate) fn console_not_as_reset(readings: &[service::Reading]) -> Vec<String> {
    CONSOLE_AS_RECEIVED
        .iter()
        .filter_map(|(item, expected)| {
            let read = readings
                .iter()
                .find(|reading| reading.item == *item)
                .map(|reading| reading.value);
            (read != Some(service::Value::Word(*expected)))
                .then(|| format!("{item:?} {read:?}, not {expected:#x}"))
        })
        .collect()
}

/// Whether the PHY's record is clean: no wait of its hardware ran out, and no
/// start found the analog master busy with what was before it. Otherwise the
/// count and the last one's site and transaction, or the host.
pub(crate) fn phy_clean(record: PhyRecord) -> Result<(), String> {
    if let Some(busy) = record.busy_master {
        return Err(format!(
            "the analog master was busy at a start, {busy:?}; {} waits ran out, the last {:?}",
            record.count, record.last
        ));
    }
    match record.last {
        None if record.count == 0 => Ok(()),
        last => Err(format!(
            "the PHY's record: {} waits ran out, the last {last:?}",
            record.count
        )),
    }
}

/// Both boards up and receiving, then their snapshots and counters after it.
/// A board whose PHY record is not clean fails the case once the rest of it
/// ran.
fn bring_up(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut stations = [[0_u8; 6]; 2];
    let mut failed = Vec::new();
    for (role, station) in [RECEIVER, SENDER].into_iter().zip(&mut stations) {
        match cx.device(role)?.call(BringUp, BRING_UP)? {
            BroughtUp::Up {
                station: up,
                lent_micros,
                channel_micros,
                phy,
                ..
            } => {
                *station = up;
                keep(cx, role, "lent-micros", &lent_micros);
                keep(cx, role, "channel-micros", &channel_micros);
                // The sender's PHY is the session's own: it has no reading of it.
                let Some(phy) = phy else {
                    continue;
                };
                let service::BroughtUpPhy {
                    register_micros,
                    temperature_dac,
                    record,
                    ..
                } = phy;
                keep(cx, role, "register-micros", &register_micros);
                let waits = cx.device(role)?.call(RegistrationWaits, STEP)?;
                keep(cx, role, "register-waits", &waits);
                keep(cx, role, "temperature-dac", &temperature_dac);
                keep(cx, role, "phy-record", &record);
                let searches = cx.device(role)?.call(PhySearches, STEP)?;
                keep(cx, role, "phy-searches", &searches);
                if let Err(record) = phy_clean(record) {
                    failed.push(format!("{role}: bring-up: {record}"));
                }
            }
            other => return Err(Failure::Fail(format!("{role}: bring-up: {other:?}"))),
        }
    }
    let [receiver, sender] = stations;
    *ADDRESSES.lock().unwrap_or_else(PoisonError::into_inner) =
        Some(Addresses { receiver, sender });
    for role in [RECEIVER, SENDER] {
        let readings = snapshot(cx, role, Snapshot::Up)?;
        keep(cx, role, "snapshot-up", &readings);
        counters(cx, role, "counters-up")?;
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

fn addresses() -> Result<Addresses, Failure> {
    ADDRESSES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .ok_or_else(|| Failure::Incomplete("no bring-up gave the addresses".to_owned()))
}

/// Each board told its peer: the sender its receiver, the receiver its
/// sender, by the addresses their bring-ups answered.
fn peer(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let Addresses { receiver, sender } = addresses()?;
    match cx.device(SENDER)?.call(Target { receiver }, STEP)? {
        Targeted::Targeted => {}
        other @ Targeted::Refused(_) => {
            return Err(Failure::Fail(format!("sender: target: {other:?}")));
        }
    }
    match cx.device(RECEIVER)?.call(Expect { sender }, STEP)? {
        Expecting::Expecting => Ok(()),
        other @ Expecting::Refused(_) => Err(Failure::Fail(format!("receiver: expect: {other:?}"))),
    }
}

/// The hand-over's rounds.
const HAND_OVERS: usize = 64;

/// The least, the median and the greatest of `spans`.
fn spread(spans: &mut [u32]) -> [u32; 3] {
    spans.sort_unstable();
    let least = spans.first().copied().unwrap_or_default();
    let median = spans.get(spans.len() / 2).copied().unwrap_or_default();
    let greatest = spans.last().copied().unwrap_or_default();
    [least, median, greatest]
}

/// The receiver's command that does no work, `HAND_OVERS` times: what one
/// crossing of the radio's hand-over costs there and back, in the hart's
/// cycles. Passes when every round is answered with its spans.
fn hand_over(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (mut down, mut held, mut up) = (Vec::new(), Vec::new(), Vec::new());
    let mut rate = 0;
    for round in 0..HAND_OVERS {
        match cx.device(RECEIVER)?.call(HandOver, STEP)? {
            HandedOver::Spans {
                down: d,
                held: h,
                up: u,
                cycles_per_micro,
            } => {
                down.push(d);
                held.push(h);
                up.push(u);
                rate = cycles_per_micro;
            }
            other @ HandedOver::Refused(_) => {
                return Err(Failure::Fail(format!(
                    "receiver: hand-over {round}: {other:?}"
                )));
            }
        }
    }
    keep(cx, RECEIVER, "hand-over-down-cycles", &spread(&mut down));
    keep(cx, RECEIVER, "hand-over-held-cycles", &spread(&mut held));
    keep(cx, RECEIVER, "hand-over-up-cycles", &spread(&mut up));
    keep(cx, RECEIVER, "cycles-per-micro", &rate);
    Ok(())
}

/// How long a step of `millis` may take to answer.
pub(crate) fn within(millis: u32) -> Duration {
    Duration::from_millis(u64::from(millis)).saturating_add(STEP)
}

/// How long the receiver's window is open before the sender is asked for its frames. Two boards take two
/// requests in no order of their own, and a window that opens behind the first thirty frames or so finds no
/// buffer left for the next, which go unanswered.
///
/// MEASURED: without a lead the window opened behind the burst's first frames in 6 of 82 windows of `tracked`,
/// once by 9.5 ms or more (runs of 25 to 29 December 2026); on 22 December a request came up to some 50 ms late.
const LEAD: Duration = Duration::from_millis(200);

/// `request` made of the sender under the receiver's window of `millis`, open since [`LEAD`]: the sender's answer,
/// which comes within `bound`, and the window's.
pub(crate) fn under_a_window<E: Whole>(
    cx: &mut Cx<'_>,
    millis: u32,
    request: E,
    bound: Duration,
) -> Result<(E::Response<'static>, Windowed), Failure> {
    let window = cx.device(RECEIVER)?.post(Window {
        millis,
        record: Record::Counts,
    })?;
    std::thread::sleep(LEAD);
    let sent = cx.device(SENDER)?.call(request, bound)?;
    let windowed = cx.device(RECEIVER)?.wait(window, within(millis))?;
    Ok((sent, windowed))
}

/// Whether the receive keeper the stop ended saw no anomaly.
pub(crate) fn kept(keeper: &service::KeeperRecord) -> Result<(), String> {
    match keeper.anomaly {
        None => Ok(()),
        Some(anomaly) => Err(format!("the keeper's anomaly {anomaly:?}: {keeper:?}")),
    }
}

/// A window's ring anomalies: the rounds that took the keeper's
/// indication.
const fn anomalies(counts: &service::Counts) -> u32 {
    counts.indications
}

/// Whether the MAC handler ran over a window that gave frames: entered, its
/// run measured, a receive taken from its latch, and no fatal assertion.
fn handled(interrupts: &service::Interrupts) -> Result<(), String> {
    if interrupts.entries == 0 || interrupts.longest_cycles == 0 {
        return Err(format!("the handler never ran: {interrupts:?}"));
    }
    if interrupts.rx_success == 0 {
        return Err(format!("no receive taken from the latch: {interrupts:?}"));
    }
    if interrupts.fatal != 0 || interrupts.fatal_word.is_some() {
        return Err(format!("a fatal assertion: {interrupts:?}"));
    }
    Ok(())
}

/// `count` turns of `kind` on the receiver, kept as `<name>-turns`, then
/// the receiver's counters as `counters-<name>`. Each turn passes R4's
/// thresholds, whatever its kind, and the power and clock words after its
/// power-down and its power-up are the first turn's of the kind.
fn turns(
    cx: &mut Cx<'_>,
    timeline: &mut Timeline,
    failed: &mut Vec<String>,
    kind: TurnKind,
    count: u32,
    name: &str,
) -> Result<(), Failure> {
    let mut turns = Vec::new();
    let mut first: Option<[Vec<service::Reading>; 2]> = None;
    for turn in 0..count {
        let began = timeline.now();
        let turned = cx.device(RECEIVER)?.call(
            Turn {
                millis: TURN_MS,
                kind,
            },
            within(TURN_MS).saturating_add(Duration::from_millis(u64::from(TURN_MS))),
        )?;
        timeline.step(&format!("{name}-turn-{turn}"), began);
        let pass = match &turned {
            Turned::Turned {
                before,
                after,
                handles,
                rf,
                keeper,
                record,
                ..
            } => {
                // The PHY's record clean: the turn's message names its last.
                phy_clean(*record).is_ok()
                    && kept(keeper).is_ok()
                    && after.sender >= R4_UNITS
                    && before.sender > 0
                    && *handles == BUFFERS
                    && after.mismatched == 0
                    && anomalies(before) == 0
                    && anomalies(after) == 0
                    && matches!(
                        (kind, rf),
                        (TurnKind::Restart, TurnedRf::Kept { .. })
                            | (TurnKind::PowerTurn, TurnedRf::PowerTurned { .. })
                    )
            }
            _ => false,
        };
        if !pass {
            failed.push(format!("{} turn {turn}: {turned:?}", name.to_uppercase()));
        }
        let ended = !matches!(turned, Turned::Turned { .. });
        turns.push(turned);
        if ended {
            break;
        }
        let words = [
            snapshot(cx, RECEIVER, Snapshot::Power(service::PowerPoint::LastDown))?,
            snapshot(cx, RECEIVER, Snapshot::Power(service::PowerPoint::LastUp))?,
        ];
        let against = first.get_or_insert_with(|| words.clone());
        for (at, (words, against)) in ["down", "up"].iter().zip(words.iter().zip(against.iter())) {
            let differs = differ(words, against);
            if !differs.is_empty() {
                failed.push(format!(
                    "{} turn {turn}: words after the power went {at} differ from the first's: {}",
                    name.to_uppercase(),
                    serde_json::json!(differs)
                ));
            }
        }
    }
    keep(cx, RECEIVER, &format!("{name}-turns"), &turns);
    let searches = cx.device(RECEIVER)?.call(PhySearches, STEP)?;
    keep(cx, RECEIVER, &format!("{name}-phy-searches"), &searches);
    counters(cx, RECEIVER, &format!("counters-{name}"))
}

/// Case C's rounds on the sender while the receiver serves R1 to R6; each
/// R's verdict is recorded, and the case fails naming every R that did.
fn case_c(cx: &mut Cx<'_>) -> Result<(), Failure> {
    // R0: the ring served once before the rounds, so that R1 begins with it
    // empty: what the air left in it since the bring-up is given here.
    let drained = cx.device(RECEIVER)?.call(
        Window {
            millis: DRAIN_MS,
            record: Record::Counts,
        },
        within(DRAIN_MS),
    )?;
    keep(cx, RECEIVER, "r0-drain", &drained);
    let rounds = cx.device(SENDER)?.post(Round { rounds: ROUNDS })?;
    let mut timeline = Timeline::new();
    let mut failed = Vec::new();
    // R1 and R2: one window, singles lent and chains copied.
    let began = timeline.now();
    let windowed = cx.device(RECEIVER)?.call(
        Window {
            millis: WINDOW_MS,
            record: Record::Chains,
        },
        within(WINDOW_MS),
    )?;
    timeline.step("r1-r2-window", began);
    keep(cx, RECEIVER, "r1-r2-window", &windowed);
    counters(cx, RECEIVER, "counters-r1-r2")?;
    match &windowed {
        Windowed::Counted {
            counts,
            spares,
            chains,
            ..
        } => {
            let anomalies = anomalies(counts);
            if !(counts.singles > 0
                && counts.sender >= R1_UNITS
                && counts.mismatched == 0
                && counts.lengths == 0
                && counts.headers == 0
                && anomalies == 0)
            {
                failed.push(format!("R1: {counts:?}, {spares} spares"));
            }
            let long = LONG_TAGS.iter().all(|tag| {
                chains.iter().any(|chain| {
                    chain.tag == *tag && chain.chains >= R2_CHAINS && chain.mismatched == 0
                })
            });
            if !(long && anomalies == 0) {
                failed.push(format!("R2: {chains:?}"));
            }
            // The MAC handler over the same window: its entries, its
            // longest run in cycles and what the window took of its latch.
            keep(cx, RECEIVER, "r1-r2-handler", &counts.interrupts);
            if let Err(reason) = handled(&counts.interrupts) {
                failed.push(format!("R1: {reason}"));
            }
        }
        other => failed.push(format!("R1 and R2: {other:?}")),
    }
    // R3: the stall, the walker's standing, then the exit by serve.
    let began = timeline.now();
    let stood = cx
        .device(RECEIVER)?
        .call(Stall { millis: STALL_MS }, within(STALL_MS))?;
    timeline.step("r3-stall", began);
    keep(cx, RECEIVER, "r3-standing", &stood);
    let began = timeline.now();
    let exit = cx.device(RECEIVER)?.call(
        Window {
            millis: EXIT_MS,
            record: Record::Counts,
        },
        within(EXIT_MS),
    )?;
    timeline.step("r3-window", began);
    keep(cx, RECEIVER, "r3-window", &exit);
    match (&stood, &exit) {
        (Stood::Standing(standing), Windowed::Counted { counts, .. }) => {
            let state = match (standing.next, standing.tail_word) {
                (service::PointsAt::Zero, service::TailWord::Completed) => Some(0),
                (service::PointsAt::Ring(at), service::TailWord::Armed) if at == standing.tail => {
                    Some(1)
                }
                _ => None,
            };
            keep(cx, RECEIVER, "r3-state", &state);
            let anomalies = anomalies(counts);
            if !(standing.cursor == service::Cursor::Steady
                && state.is_some()
                && counts.sender >= R3_UNITS
                && counts.mismatched == 0
                && anomalies == 0)
            {
                failed.push(format!("R3: {standing:?}, {counts:?}"));
            }
        }
        (stood, exit) => failed.push(format!("R3: {stood:?}, {exit:?}")),
    }
    // R4: runs asked again at once: Wi-Fi's power goes off and on with RF open,
    // and nothing wakes.
    turns(
        cx,
        &mut timeline,
        &mut failed,
        TurnKind::Restart,
        TURNS,
        "r4",
    )?;
    // R7: turns of power with RF woken, then the words of the points.
    turns(
        cx,
        &mut timeline,
        &mut failed,
        TurnKind::PowerTurn,
        POWER_TURNS,
        "r7",
    )?;
    power_words(cx)?;
    // The sender's rounds.
    let sent = cx.device(SENDER)?.wait(rounds, ROUNDS_TIMEOUT)?;
    keep(cx, SENDER, "rounds", &sent);
    counters(cx, SENDER, "counters-rounds")?;
    keep(cx, RECEIVER, "steps", &timeline.steps);
    // The sender must outlast the receiver's last step: a turn after the
    // rounds' end hears nothing, and that says nothing of the radio.
    let last_step = timeline.steps.last().map_or(0, |(_, _, ended)| *ended);
    if let Sent::Sent { micros, .. } = &sent {
        let ended = u64::from(*micros / 1_000);
        if ended < last_step {
            return Err(Failure::Incomplete(format!(
                "the sender's rounds ended at {ended} ms, before the receiver's last step at {last_step} ms ({} rounds too few); failures noted: {}",
                ROUNDS,
                if failed.is_empty() {
                    "none".to_owned()
                } else {
                    failed.join("; ")
                }
            )));
        }
    }
    match &sent {
        Sent::Sent { .. } => {}
        Sent::Failed(stopped) => {
            // The sender's clock counts from its step's start, the host's from
            // the post: the two differ by the request's way to the board.
            let at = u64::from(stopped.micros / 1_000);
            let during = timeline.during(at);
            keep(
                cx,
                SENDER,
                "rounds-failure",
                // The queue's raised events say how the failed round's frame
                // ended at the MAC: completed, timed out or collided.
                &serde_json::json!({
                    "millis": at,
                    "receiver_step": during,
                    "raised": stopped.queue.raised,
                }),
            );
            failed.push(format!(
                "case C: {stopped:?}, the receiver at {}",
                during.unwrap_or("no step")
            ));
        }
        other @ Sent::Refused(_) => failed.push(format!("case C: {other:?}")),
    }
    // The power codes the sender's ordinary queue holds after its rounds:
    // the codes its last frames were sent with.
    let sender_up = snapshot(cx, SENDER, Snapshot::Up)?;
    let queue_power: Vec<_> = sender_up
        .iter()
        .filter(|reading| reading.item == service::Item::MacTxQueuePower)
        .collect();
    keep(cx, SENDER, "queue-power-after-case-c", &queue_power);
    if failed.is_empty() {
        return Ok(());
    }
    // A failure is what the pair studies: both boards still answer their
    // snapshot, and the counters where the radio is still up (a turn that
    // failed took it down, and refuses them). The stop case stops them.
    for role in [RECEIVER, SENDER] {
        let readings = snapshot(cx, role, Snapshot::Up)?;
        keep(cx, role, "snapshot-after-failure", &readings);
        let counted = cx.device(role)?.call(ReceiveCounters, STEP)?;
        keep(cx, role, "counters-after-failure", &counted);
    }
    Err(Failure::Fail(failed.join("; ")))
}

/// The receiver's steps, each from its request to its answer, in
/// milliseconds since the sender's rounds were posted.
struct Timeline {
    posted: Instant,
    steps: Vec<(String, u64, u64)>,
}

impl Timeline {
    fn new() -> Self {
        Self {
            posted: Instant::now(),
            steps: Vec::new(),
        }
    }

    fn now(&self) -> u64 {
        u64::try_from(self.posted.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn step(&mut self, name: &str, began: u64) {
        let ended = self.now();
        self.steps.push((name.to_owned(), began, ended));
    }

    /// The step that ran at `millis`, or none.
    fn during(&self, millis: u64) -> Option<&str> {
        self.steps
            .iter()
            .find(|(_, began, ended)| (*began..=*ended).contains(&millis))
            .map(|(name, ..)| name.as_str())
    }
}

/// Both boards stop: the walker's edge, the stop request and its hold, the
/// reset after a stop, the release.
fn stop(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for role in [RECEIVER, SENDER] {
        match cx.device(role)?.call(Stop, STEP)? {
            Stopped::Stopped { micros, keeper } => {
                keep(cx, role, "stop-micros", &micros);
                if let Some(keeper) = keeper {
                    keep(cx, role, "stop-keeper", &keeper);
                    kept(&keeper).map_err(|reason| Failure::Fail(format!("{role}: {reason}")))?;
                }
            }
            other => return Err(Failure::Fail(format!("{role}: stop: {other:?}"))),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clean record passes; one with a wait run out fails naming its
    /// count and its last site.
    #[test]
    fn a_phy_record_with_a_wait_run_out_fails_naming_its_site() {
        assert_eq!(phy_clean(PhyRecord::default()), Ok(()));
        let failed = phy_clean(PhyRecord {
            count: 2,
            last: Some(service::ExhaustedWait {
                site: service::WaitSite::ColdOpenI2c,
                transaction: service::Transaction::SdmStable,
            }),
            busy_master: None,
        });
        let message = failed.expect_err("a wait ran out");
        assert!(message.contains("2 waits"), "{message}");
        assert!(message.contains("ColdOpenI2c"), "{message}");
        assert!(message.contains("SdmStable"), "{message}");
    }

    /// A start that found the analog master busy fails, though its pulse freed the
    /// host and no wait ran out.
    #[test]
    fn a_master_found_busy_fails_naming_its_start() {
        let failed = phy_clean(PhyRecord {
            busy_master: Some(service::BusyMaster {
                site: service::WaitSite::RegistrationMasterReset,
                host: service::MasterHost::Host1,
            }),
            ..PhyRecord::default()
        });
        let message = failed.expect_err("a host was busy");
        assert!(message.contains("RegistrationMasterReset"), "{message}");
        assert!(message.contains("Host1"), "{message}");
    }

    /// The harness refuses a run whose scenario names a case in two groups.
    #[test]
    fn a_case_s_name_is_in_one_group() {
        let mut names: Vec<&str> = GROUPS
            .iter()
            .flat_map(|group| group.cases.iter().map(|case| case.name))
            .collect();
        let all = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), all);
    }

    #[test]
    fn a_keeper_s_anomaly_fails_its_stop() {
        assert_eq!(kept(&service::KeeperRecord::default()), Ok(()));
        let anomaly = service::KeeperRecord {
            anomaly: Some(service::AnomalySeen::DoorbellPending),
            ..service::KeeperRecord::default()
        };
        assert!(kept(&anomaly).is_err());
    }

    #[test]
    fn the_handler_ran_only_with_entries_a_receive_and_no_fatal_assertion() {
        let ran = service::Interrupts {
            entries: 40,
            longest_cycles: 300,
            rx_success: 12,
            ..service::Interrupts::default()
        };
        assert_eq!(handled(&ran), Ok(()));
        assert!(
            handled(&service::Interrupts::default()).is_err(),
            "never ran"
        );
        let silent = service::Interrupts {
            rx_success: 0,
            ..ran
        };
        assert!(handled(&silent).is_err(), "no receive");
        let fatal = service::Interrupts {
            fatal: 1,
            fatal_word: Some(0x0020_0000),
            ..ran
        };
        assert!(handled(&fatal).is_err(), "a fatal assertion");
    }

    fn word(item: service::Item, value: u32) -> service::Reading {
        service::Reading {
            item,
            index: 0,
            value: service::Value::Word(value),
        }
    }

    /// The console's words as received in the runs of
    /// `HW_S31_CONSOLE_WORDS_AS_RECEIVED_20261129`, beside another word.
    fn received() -> Vec<service::Reading> {
        vec![
            word(service::Item::ResetCause, 0x17),
            word(service::Item::HpSysClkrstRef160mCtrl0, 0x102),
            word(service::Item::ConsoleKept, 1),
        ]
    }

    #[test]
    fn the_console_s_words_as_received_pass_whatever_the_other_words() {
        let mut readings = received();
        readings[0] = word(service::Item::ResetCause, 3);
        assert!(console_not_as_reset(&readings).is_empty());
    }

    #[test]
    fn a_console_word_that_changed_or_is_missing_is_named() {
        let mut readings = received();
        readings[2] = word(service::Item::ConsoleKept, 0);
        readings.retain(|reading| reading.item != service::Item::HpSysClkrstRef160mCtrl0);
        let named = console_not_as_reset(&readings);
        assert_eq!(named.len(), 2, "{named:?}");
        assert!(named[0].starts_with("ConsoleKept"), "{named:?}");
        assert!(named[1].starts_with("HpSysClkrstRef160mCtrl0"), "{named:?}");
    }

    #[test]
    fn an_unreadable_console_word_is_named() {
        let mut readings = received();
        readings[2].value = service::Value::Unreadable;
        assert_eq!(console_not_as_reset(&readings).len(), 1);
    }

    #[test]
    fn the_rounds_outlast_the_receiver_s_schedule_at_the_counted_round_with_margin() {
        let sending_micros = u64::from(ROUNDS) * u64::from(COUNTED_ROUND_MICROS);
        let schedule_micros = u64::from(RECEIVER_SCHEDULE_MS) * 1_000;
        assert!(sending_micros >= schedule_micros * 3 / 2 - u64::from(COUNTED_ROUND_MICROS));
        assert!(sending_micros < schedule_micros * 3 / 2 + u64::from(COUNTED_ROUND_MICROS));
        assert!(ROUNDS_TIMEOUT.as_micros() > u128::from(sending_micros));
    }

    #[test]
    fn a_failure_s_moment_names_the_receiver_s_step_that_ran_then() {
        let mut timeline = Timeline::new();
        timeline.steps = vec![
            ("r1-r2-window".to_owned(), 5, 2_010),
            ("r3-stall".to_owned(), 2_015, 2_120),
            ("r4-turn-0".to_owned(), 2_130, 2_600),
        ];
        assert_eq!(timeline.during(2_100), Some("r3-stall"));
        assert_eq!(timeline.during(2_010), Some("r1-r2-window"));
        assert_eq!(timeline.during(2_125), None, "between two steps");
        assert_eq!(timeline.during(9_000), None, "after the last");
    }
}
