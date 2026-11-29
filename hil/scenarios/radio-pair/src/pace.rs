//! The PHY's operations at their pace (a measuring branch): the
//! registration on three boots, then each operation back to back and at its
//! period with the sender's addressed frames served by the ring between two.
//! Every page of samples is kept when it is answered.

use std::time::Duration;

use oer_hil_services_radio_pair::{
    BringUp, BroughtUp, Burst, Bursted, Expect, Expecting, OPERATIONS, Op, Operate, Operated, To,
};
use oer_tools_hil_harness::{Cx, Failure};

use crate::first_frame::{fresh_sender, target};
use crate::ring_full::burst_bound;
use crate::{BRING_UP, RECEIVER, SENDER, STEP, keep};

/// The registrations: one a boot.
const BOOTS: usize = 3;
/// The sender's addressed frames' length and gap: a few hundred a second.
const LENGTH: u16 = 200;
const GAP_MICROS: u32 = 3_000;

/// One series: its name, operation, count and period (zero: back to back).
struct Series {
    name: &'static str,
    op: Op,
    count: usize,
    period_millis: u16,
}

const SERIES: [Series; 7] = [
    Series {
        name: "track-warm",
        op: Op::Track,
        count: 100,
        period_millis: 0,
    },
    Series {
        name: "track-pace",
        op: Op::Track,
        count: 100,
        period_millis: 1_000,
    },
    Series {
        name: "track-transmit-pace",
        op: Op::TrackTransmit,
        count: 20,
        period_millis: 1_000,
    },
    Series {
        name: "channel-warm",
        op: Op::Channel,
        count: 50,
        period_millis: 0,
    },
    Series {
        name: "channel-pace",
        op: Op::Channel,
        count: 50,
        period_millis: 100,
    },
    Series {
        name: "rf-warm",
        op: Op::CloseWake,
        count: 50,
        period_millis: 0,
    },
    Series {
        name: "rf-pace",
        op: Op::CloseWake,
        count: 50,
        period_millis: 100,
    },
];

/// The sender's frames for a series: its periods' length, and two seconds.
fn frames_for(series: &Series) -> u16 {
    let millis = series
        .count
        .saturating_mul(usize::from(series.period_millis))
        .saturating_add(2_000);
    u16::try_from(millis.saturating_mul(1_000).checked_div(GAP_MICROS as usize).unwrap_or(0)).unwrap_or(u16::MAX)
}

/// How long a page of `count` operations may take.
fn page_bound(count: usize, period_millis: u16) -> Duration {
    STEP.saturating_add(Duration::from_millis(
        (count as u64).saturating_mul(u64::from(period_millis) + 2_000),
    ))
}

pub(crate) fn phy_pace(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let mut station = None;
    for boot in 0..BOOTS {
        let receiver = cx.device(RECEIVER)?;
        receiver.reset()?;
        let up = receiver.call(BringUp, BRING_UP)?;
        keep(cx, RECEIVER, &format!("pace/registration/{boot}"), &up);
        match up {
            BroughtUp::Up { station: up, .. } => station = Some(up),
            other => return Err(Failure::Fail(format!("receiver: bring-up: {other:?}"))),
        }
    }
    let station = station.ok_or_else(|| Failure::Incomplete("no bring-up".to_owned()))?;
    target(cx, station)?;
    match cx.device(RECEIVER)?.call(Expect { sender }, STEP)? {
        Expecting::Expecting => {}
        other => return Err(Failure::Fail(format!("receiver: expect: {other:?}"))),
    }
    for series in &SERIES {
        let frames = frames_for(series);
        let posted = cx.device(SENDER)?.post(Burst {
            to: To::Receiver { length: LENGTH },
            frames,
            gap_micros: GAP_MICROS,
        })?;
        let mut done = 0;
        let mut page = 0_u32;
        while done < series.count {
            let count = series.count.saturating_sub(done).min(OPERATIONS);
            let operated = cx.device(RECEIVER)?.call(
                Operate {
                    op: series.op,
                    count: u8::try_from(count).unwrap_or(u8::MAX),
                    period_millis: series.period_millis,
                },
                page_bound(count, series.period_millis),
            )?;
            // Kept when it is answered, a failed page's included.
            keep(
                cx,
                RECEIVER,
                &format!("pace/{}/{page}", series.name),
                &operated,
            );
            match operated {
                Operated::Done { .. } => {}
                other => {
                    return Err(Failure::Fail(format!(
                        "receiver: {} page {page}: {other:?}",
                        series.name
                    )));
                }
            }
            done = done.saturating_add(count);
            page = page.saturating_add(1_u32);
        }
        let sent: Bursted = cx.device(SENDER)?.wait(posted, burst_bound(frames))?;
        keep(cx, SENDER, &format!("pace/{}/sent", series.name), &sent);
    }
    Ok(())
}
