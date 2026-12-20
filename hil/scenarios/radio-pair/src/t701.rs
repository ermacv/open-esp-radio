//! TRIAL (tasks/701, not for a PR): stand rows 1, 2 and 5 at the sender's
//! stop. The receiver runs once; each sample is one boot of the sender,
//! brought up, told its receiver and stopped with the facts. Run alone:
//! `--case t701-stop-facts`.

use oer_hil_services_radio_pair::{StopFacted, StopFacts};
use oer_tools_hil_harness::{Cx, Failure};

use crate::first_frame::{fresh_receiver, fresh_sender};
use crate::{SENDER, STEP, keep};

/// One run: its name, its request and its samples.
struct Run {
    name: &'static str,
    request: StopFacts,
    samples: u32,
}

const RUNS: [Run; 3] = [
    // Rows 1 and 2: no frame on the queue.
    Run {
        name: "keys-and-block-ack",
        request: StopFacts {
            frames: 0,
            length: 1_500,
            stop_after_micros: 0,
        },
        samples: 5,
    },
    // Row 5: three frames of 1 500 octets at 6 Mb/s (about 2 ms each on
    // the air), the stop 300 us after the start: the first frame on the air.
    Run {
        name: "chain-on-air",
        request: StopFacts {
            frames: 3,
            length: 1_500,
            stop_after_micros: 300,
        },
        samples: 10,
    },
    // Row 5: the stop at once after the start: the chain published, its
    // first frame in its backoff or just on the air.
    Run {
        name: "chain-at-once",
        request: StopFacts {
            frames: 3,
            length: 1_500,
            stop_after_micros: 0,
        },
        samples: 5,
    },
];

pub(crate) fn t701_stop_facts(cx: &mut Cx<'_>) -> Result<(), Failure> {
    // The receiver's address only: the sender's station is learnt below.
    let first = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, first)?;
    let mut failed = Vec::new();
    for run in &RUNS {
        for sample in 0..run.samples {
            fresh_sender(cx, Some(station))?;
            let facted: StopFacted = cx.device(SENDER)?.call(run.request, STEP)?;
            keep(
                cx,
                SENDER,
                &format!("t701-{}-{sample}", run.name),
                &serde_json::json!({
                    "request": run.request,
                    "facted": facted,
                }),
            );
            if !matches!(facted, StopFacted::Stopped(_)) {
                failed.push(format!("{} {sample}: {facted:?}", run.name));
                break;
            }
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}
