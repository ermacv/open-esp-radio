//! Step 13's last two questions of the stand (a trial's cases): a frame on the
//! air as its key's entry is cleared, and the Timestamp of a beacon sent on
//! queue 4. They keep what was seen and judge the method alone.

use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::{RECEIVER, SENDER, STEP, keep};
use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair as service;
use service::{
    BeaconRan, BeaconRun, Beacons, KeyKind, KeyRace, Medium, Sealed, SealedSent, TrialKept,
    TrialPage, TrialPaged,
};
use std::time::Duration;

const CLEARS: u8 = 100;
const LENGTH: u16 = 1_500;

fn pages(
    cx: &mut Cx<'_>,
) -> Result<
    (
        Vec<service::KeyClear>,
        Vec<service::KeyUnit>,
        Vec<service::BeaconSeen>,
    ),
    Failure,
> {
    let (mut clears, mut units, mut beacons) = (Vec::new(), Vec::new(), Vec::new());
    for page in 0..=u8::MAX {
        match cx.device(RECEIVER)?.call(TrialPage { page }, STEP)? {
            TrialPaged::Page {
                clears: c,
                units: u,
                beacons: b,
            } => {
                if c.is_empty() && u.is_empty() && b.is_empty() {
                    break;
                }
                clears.extend(c);
                units.extend(u);
                beacons.extend(b);
            }
            TrialPaged::Refused(refusal) => {
                return Err(Failure::Fail(format!("receiver: page: {refusal:?}")));
            }
        }
    }
    Ok((clears, units, beacons))
}

/// Stops with a key in every entry, then a key of the next run at work.
pub(crate) fn erased(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    let mut words = Vec::new();
    for turn in 0..6 {
        // Frames through the stop at every second turn.
        let posted = if turn % 2 == 0 {
            Some(cx.device(SENDER)?.post(service::Burst {
                to: service::To::Receiver { length: 1_000 },
                frames: 1_500,
                gap_micros: 0,
                rate: service::Rate::Ofdm6M,
            })?)
        } else {
            None
        };
        let turned = cx.device(RECEIVER)?.call(
            service::Turn {
                millis: 20,
                kind: service::TurnKind::Restart,
            },
            Duration::from_secs(12),
        )?;
        if !matches!(turned, service::Turned::Turned { .. }) {
            return Err(Failure::Fail(format!("turn {turn}: {turned:?}")));
        }
        if let Some(posted) = posted {
            let _sent: service::Bursted = cx
                .device(SENDER)?
                .wait(posted, crate::ring_full::burst_bound(1_500))?;
        }
        words.push(cx.device(RECEIVER)?.call(service::ResetWords, STEP)?);
    }
    keep(cx, RECEIVER, "erased", &words);
    raced(cx, KeyKind::Pairwise, "key-after-an-erasure")
}

/// Half an hour of frames and passes, the watchdog's word asked and kept each
/// minute: a lease of the stand ends at an hour.
pub(crate) fn hour(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    let turned = cx.device(RECEIVER)?.call(
        service::Turn {
            millis: 20,
            kind: service::TurnKind::Restart,
        },
        Duration::from_secs(5),
    )?;
    let begun = cx.device(RECEIVER)?.call(service::ResetWords, STEP)?;
    keep(cx, RECEIVER, "hour-begins", &(turned, begun));
    let mut told = 0_u32;
    for minute in 0..27 {
        let began = std::time::Instant::now();
        let mut frames = 0_u32;
        while began.elapsed() < Duration::from_secs(60) {
            if minute % 2 == 1 {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            let posted = cx.device(SENDER)?.post(service::Burst {
                to: service::To::Receiver { length: 1_000 },
                frames: 250,
                gap_micros: 2_000,
                rate: service::Rate::Ofdm6M,
            })?;
            let windowed = cx.device(RECEIVER)?.call(
                service::Window {
                    millis: 1_200,
                    record: service::Record::Counts,
                },
                Duration::from_secs(5),
            )?;
            if let service::Windowed::Counted { counts, .. } = windowed {
                frames = frames.saturating_add(counts.patterns);
            }
            let _sent: service::Bursted = cx
                .device(SENDER)?
                .wait(posted, crate::ring_full::burst_bound(250))?;
        }
        let searches = cx.device(RECEIVER)?.call(service::PhySearches, STEP)?;
        let words = cx.device(RECEIVER)?.call(service::ResetWords, STEP)?;
        let service::ResetWordsRead::Read { measured, .. } = words else {
            return Err(Failure::Fail(format!("minute {minute}: {words:?}")));
        };
        told += u32::from(measured.f[1] != 0);
        keep(
            cx,
            RECEIVER,
            "hour-minute",
            &serde_json::json!({
                "minute": minute,
                "frames": frames,
                "searches": searches,
                "enable": measured.f[1],
                "control": measured.f[2],
            }),
        );
    }
    stop_receiver(cx)?;
    keep(cx, RECEIVER, "hour-told", &told);
    Ok(())
}

fn race(cx: &mut Cx<'_>, kind: KeyKind, name: &str) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    raced(cx, kind, name)
}

fn raced(cx: &mut Cx<'_>, kind: KeyKind, name: &str) -> Result<(), Failure> {
    let posted = cx.device(SENDER)?.post(Sealed {
        kind,
        frames: 1_500,
        length: LENGTH,
    })?;
    std::thread::sleep(Duration::from_millis(300));
    let kept: TrialKept = cx.device(RECEIVER)?.call(
        KeyRace {
            kind,
            clears: CLEARS,
        },
        Duration::from_secs(20),
    )?;
    let sent: SealedSent = cx.device(SENDER)?.wait(posted, Duration::from_secs(30))?;
    let (clears, units, _) = pages(cx)?;
    stop_receiver(cx)?;
    keep(
        cx,
        RECEIVER,
        name,
        &serde_json::json!({ "kept": kept, "sent": sent, "clears": clears, "units": units }),
    );
    match kept {
        TrialKept::Kept { clears, units, .. } if clears > 0 && units > 0 => Ok(()),
        other => Err(Failure::Fail(format!(
            "receiver: {name}: {other:?}, {sent:?}"
        ))),
    }
}

pub(crate) fn key_pairwise(cx: &mut Cx<'_>) -> Result<(), Failure> {
    race(cx, KeyKind::Pairwise, "key-race-pairwise")
}

pub(crate) fn key_group(cx: &mut Cx<'_>) -> Result<(), Failure> {
    race(cx, KeyKind::Group, "key-race-group")
}

/// Twenty beacons a run: queue 0 and queue 4, alone and held back by a busy
/// channel for 11.4 ms, twice in turn.
pub(crate) fn beacon_timestamp(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    fresh_receiver(cx, sender)?;
    let mut runs = Vec::new();
    let mut failed = Vec::new();
    let mut mark = 0x100_u16;
    for _turn in 0..2 {
        for queue in [0_u8, 4] {
            for medium in [Medium::Free, Medium::Busy(11_400)] {
                let posted = cx.device(RECEIVER)?.post(Beacons { millis: 2_500 })?;
                std::thread::sleep(Duration::from_millis(300));
                let request = BeaconRun {
                    queue,
                    repeats: service::BEACONS as u8,
                    medium,
                    mark,
                };
                mark = mark.wrapping_add(0x20);
                let sent: BeaconRan = cx.device(SENDER)?.call(request, Duration::from_secs(5))?;
                let kept: TrialKept = cx.device(RECEIVER)?.wait(posted, Duration::from_secs(8))?;
                let (_, _, beacons) = pages(cx)?;
                if beacons.is_empty() {
                    failed.push(format!("{request:?}: no beacon came"));
                }
                runs.push(serde_json::json!({
                    "request": request,
                    "sent": sent,
                    "kept": kept,
                    "beacons": beacons,
                }));
            }
        }
    }
    stop_receiver(cx)?;
    keep(cx, RECEIVER, "beacon-timestamp", &runs);
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}
