//! `console-cycle` (`tasks/479`): the console after its 160 MHz reference's
//! gate is closed and opened again, the radio down. For each means, three
//! times: the receiver acknowledges, cuts the console (the means and the
//! gate's cycle), and the host opens the console again and asks what the
//! probe kept. A console that does not come back is recovered by a reset of
//! the board before the next try. The results are the case's measures; its
//! verdict is that every try ended in one of its two outcomes.

use oer_hil_services_radio_pair::{ConsoleCycle, ConsoleCycling, ConsoleMeans, ConsoleRecord};
use oer_tools_hil_harness::{Cx, Failure};

use crate::{RECEIVER, STEP, keep};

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
        kept: oer_hil_services_radio_pair::ConsoleRecorded,
    },
    /// No console answered within the harness's bound; the board was reset.
    Dead { reason: String },
}

/// One try of `means`: its outcome.
fn one(cx: &mut Cx<'_>, means: ConsoleMeans) -> Result<Outcome, Failure> {
    match cx.device(RECEIVER)?.call(ConsoleCycle { means }, STEP)? {
        ConsoleCycling::Cycling => {}
        refused @ ConsoleCycling::Refused(_) => {
            return Err(Failure::Fail(format!("{means:?}: {refused:?}")));
        }
    }
    match cx.device(RECEIVER)?.reopen_console() {
        Ok(reopenings) => {
            let kept = cx.device(RECEIVER)?.call(ConsoleRecord, STEP)?;
            Ok(Outcome::Answered { reopenings, kept })
        }
        Err(Failure::Incomplete(reason)) => {
            // The console stays dead: a reset of the board brings it back
            // for the next try (`HW_S31_REF160M_GATE_HOLDS_CONSOLE_20261128`).
            cx.device(RECEIVER)?.reset()?;
            Ok(Outcome::Dead { reason })
        }
        Err(other) => Err(other),
    }
}

pub(crate) fn console_cycle(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.device(RECEIVER)?.reset()?;
    let mut samples = Vec::new();
    for means in [ConsoleMeans::Nothing, ConsoleMeans::Pad] {
        for _ in 0..TRIES {
            let outcome = one(cx, means)?;
            samples.push(serde_json::json!({ "means": means, "outcome": outcome }));
        }
    }
    keep(cx, RECEIVER, "console-cycle", &samples);
    Ok(())
}
