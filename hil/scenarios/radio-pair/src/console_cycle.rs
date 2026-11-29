//! `console-cycle` (`tasks/479`): the console after its 160 MHz reference's
//! gate is closed and opened again, the radio down; and, as a fifth means,
//! the console's words written back unchanged with the gate left alone.
//! For each means, three times (`Rewrite` asks on the link that stayed
//! open, and never reopens): the receiver acknowledges and cuts the console (the
//! means and the gate's cycle); the host waits past the probe's whole cycle,
//! opens the console again on the running boot and asks what the probe
//! kept. A console that does not come back, before the reopening's Hello or
//! after it, is that try's outcome and is recovered by a reset of the board
//! before the next. The results are the case's measures; its verdict is that
//! every try ended in one of its outcomes. The case also keeps the table of
//! the console's words as received at each start the run saw.

use std::sync::PoisonError;
use std::time::Duration;

use oer_hil_services_radio_pair::{
    CONSOLE_CYCLE_BOUND_MICROS, ConsoleCycle, ConsoleCycling, ConsoleMeans, ConsoleRecord,
    ConsoleRecorded,
};
use oer_tools_hil_harness::{Cx, Failure};

use crate::{CONSOLE_RECEIVED, RECEIVER, STEP, Snapshot, console_received, keep, snapshot};

/// The tries of each means.
const TRIES: u32 = 3;

/// One try's outcome.
#[derive(Debug, serde::Serialize)]
enum Outcome {
    /// The running boot answered on the reopened console, after
    /// `reopenings` reopenings that found no console (above zero: the host
    /// saw the device leave), and told what it kept.
    Answered {
        reopenings: usize,
        kept: ConsoleRecorded,
    },
    /// The running boot answered the reopening's Hello, then not the
    /// question of what it kept; the board was reset.
    SilentAfterHello { reopenings: usize, reason: String },
    /// No console answered within the harness's bound; the board was reset.
    Dead { reason: String },
    /// `Rewrite`: the record answered on the link that was open, which the
    /// host never closed: the session was kept.
    SessionKept { kept: ConsoleRecorded },
    /// `Rewrite`: the link that was open did not answer the record: the
    /// session was cut; the board was reset.
    SessionCut { reason: String },
}

/// The board reset after a dead console, and its start's row of the table.
fn recover(cx: &mut Cx<'_>) -> Result<(), Failure> {
    // The console stays dead: a reset of the board brings it back for the
    // next try (`HW_S31_REF160M_GATE_HOLDS_CONSOLE_20261128`).
    cx.device(RECEIVER)?.reset()?;
    let readings = snapshot(cx, RECEIVER, Snapshot::Cold)?;
    console_received(RECEIVER, "the harness's reset", &readings);
    Ok(())
}

/// One try of `means`: its outcome.
fn one(cx: &mut Cx<'_>, means: ConsoleMeans) -> Result<Outcome, Failure> {
    match cx.device(RECEIVER)?.call(ConsoleCycle { means }, STEP)? {
        ConsoleCycling::Cycling => {}
        refused @ ConsoleCycling::Refused(_) => {
            return Err(Failure::Fail(format!("{means:?}: {refused:?}")));
        }
    }
    // The probe's whole cycle runs before the console is opened again: an
    // earlier Hello could be answered by the console it is about to cut.
    std::thread::sleep(Duration::from_micros(CONSOLE_CYCLE_BOUND_MICROS));
    if means == ConsoleMeans::Rewrite {
        // The session itself is the question: the host keeps its link, so
        // that a cut that healed during the wait is not read as a console
        // that never left.
        return match cx.device(RECEIVER)?.call(ConsoleRecord, STEP) {
            Ok(kept) => Ok(Outcome::SessionKept { kept }),
            Err(Failure::Incomplete(reason)) => {
                recover(cx)?;
                Ok(Outcome::SessionCut { reason })
            }
            Err(other) => Err(other),
        };
    }
    let reopenings = match cx.device(RECEIVER)?.reopen_console() {
        Ok(reopenings) => reopenings,
        Err(Failure::Incomplete(reason)) => {
            recover(cx)?;
            return Ok(Outcome::Dead { reason });
        }
        Err(other) => return Err(other),
    };
    match cx.device(RECEIVER)?.call(ConsoleRecord, STEP) {
        Ok(kept) => Ok(Outcome::Answered { reopenings, kept }),
        Err(Failure::Incomplete(reason)) => {
            recover(cx)?;
            Ok(Outcome::SilentAfterHello { reopenings, reason })
        }
        Err(other) => Err(other),
    }
}

pub(crate) fn console_cycle(cx: &mut Cx<'_>) -> Result<(), Failure> {
    recover(cx)?;
    let mut samples = Vec::new();
    for means in [
        ConsoleMeans::Nothing,
        ConsoleMeans::Pad,
        ConsoleMeans::ClockReset,
        ConsoleMeans::PadClockReset,
        ConsoleMeans::Rewrite,
    ] {
        for _ in 0..TRIES {
            let outcome = one(cx, means)?;
            samples.push(serde_json::json!({ "means": means, "outcome": outcome }));
        }
    }
    keep(cx, RECEIVER, "console-cycle", &samples);
    let received = CONSOLE_RECEIVED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    keep(cx, RECEIVER, "console-received", &received);
    Ok(())
}
