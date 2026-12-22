//! TRIAL (tasks/717, not for a PR): what a build without one vendor's operation
//! leaves behind it. One boot: the registration, a tracking pass that
//! recalibrates, power turns; after each the registration's words and analog
//! registers and a burst at 54 Mb/s. It judges nothing: the host compares runs.

use oer_hil_services_radio_pair::{
    self as service, Burst, Bursted, PassThreshold, Passes, PassesSet, Peek, PeekAt, Peeked,
    PhySearches, Rate, Record, SetPasses, To, Turn, TurnKind, Turned, TurnedRf, Window, Windowed,
};
use oer_tools_hil_harness::{Cx, Failure};

use crate::figures::mac;
use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::ring_full::burst_bound;
use crate::{RECEIVER, SENDER, STEP, Snapshot, keep, snapshot, within};

const FRAMES: u16 = 1_000;
const WINDOW_MS: u32 = 2_500;
const TURNS: u32 = 5;
const TURN_MS: u32 = 100;
const PASSES_MS: u32 = 600;

pub(crate) fn marks(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    let up = snapshot(cx, RECEIVER, Snapshot::Up)?;
    keep(cx, RECEIVER, "marks/up", &up);
    moment(cx, "registered", PeekAt::BroughtUp)?;
    passes(
        cx,
        Passes::Every {
            millis: 200,
            threshold: PassThreshold::Zero,
        },
    )?;
    let drain = Window {
        millis: PASSES_MS,
        record: Record::Counts,
    };
    cx.device(RECEIVER)?.call(drain, within(PASSES_MS))?;
    let tally = passes(cx, Passes::Vendor)?;
    keep(cx, RECEIVER, "marks/passes", &tally);
    if tally.recalibrated == 0 {
        return Err(Failure::Fail(format!("no pass recalibrated: {tally:?}")));
    }
    moment(cx, "tracked", PeekAt::Tracked)?;
    for turn in 0..TURNS {
        let turned = cx.device(RECEIVER)?.call(
            Turn {
                millis: TURN_MS,
                kind: TurnKind::PowerTurn,
            },
            within(TURN_MS).saturating_add(within(TURN_MS)),
        )?;
        keep(cx, RECEIVER, &format!("marks/turn-{turn}"), &turned);
        if !matches!(
            turned,
            Turned::Turned {
                rf: TurnedRf::PowerTurned { .. },
                ..
            }
        ) {
            return Err(Failure::Fail(format!("turn {turn}: {turned:?}")));
        }
    }
    moment(cx, "woken", PeekAt::Woken)?;
    let searches = cx.device(RECEIVER)?.call(PhySearches, STEP)?;
    keep(cx, RECEIVER, "marks/searches", &searches);
    stop_receiver(cx)
}

/// The values read at `at`, and a burst after it.
fn moment(cx: &mut Cx<'_>, name: &str, at: PeekAt) -> Result<(), Failure> {
    let mut values = Vec::new();
    let mut page = 0_u16;
    loop {
        match cx.device(RECEIVER)?.call(Peek { at, page }, STEP)? {
            Peeked::Page {
                pages,
                values: these,
                ..
            } => {
                values.extend(these);
                page = page.saturating_add(1);
                if page >= pages {
                    break;
                }
            }
            Peeked::Refused(refusal) => {
                return Err(Failure::Fail(format!("peek {at:?} {page}: {refusal:?}")));
            }
        }
    }
    let words = service::PEEK_WORDS
        .iter()
        .map(|address| format!("{address:#010x}"));
    let analog = service::PEEK_ANALOG
        .iter()
        .map(|(block, index)| format!("{block},{index}"));
    let named: Vec<(String, u32)> = words.chain(analog).zip(values).collect();
    keep(cx, RECEIVER, &format!("marks/{name}/values"), &named);
    let before = mac(cx)?;
    let opened = cx.device(RECEIVER)?.post(Window {
        millis: WINDOW_MS,
        record: Record::Counts,
    })?;
    let sent: Bursted = cx.device(SENDER)?.call(
        Burst {
            to: To::Receiver { length: 1_500 },
            frames: FRAMES,
            gap_micros: 0,
            rate: Rate::Ofdm54M,
        },
        burst_bound(FRAMES),
    )?;
    let windowed: Windowed = cx.device(RECEIVER)?.wait(opened, within(WINDOW_MS))?;
    let after = mac(cx)?;
    keep(
        cx,
        RECEIVER,
        &format!("marks/{name}/burst"),
        &serde_json::json!({ "sent": sent, "window": windowed, "mac_before": before, "mac_after": after }),
    );
    Ok(())
}

fn passes(cx: &mut Cx<'_>, passes: Passes) -> Result<service::PassTally, Failure> {
    match cx.device(RECEIVER)?.call(SetPasses { passes }, STEP)? {
        PassesSet::Set(tally) => Ok(tally),
        other @ PassesSet::Refused(_) => Err(Failure::Fail(format!("receiver: {other:?}"))),
    }
}
