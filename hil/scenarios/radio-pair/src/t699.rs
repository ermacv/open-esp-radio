//! TRIAL (tasks/699, not for a PR): the transmit facts E1 to E3 on today's
//! sender path, the receiver counting the sender's frames where a run
//! sends to it. Run alone: `--case t699-facts`.

use oer_hil_services_radio_pair::{
    self as service, Record, TxFact, TxFactTo, TxFacted, TxFacts, Window, Windowed,
};
use oer_tools_hil_harness::{Cx, Failure};

use crate::first_frame::{fresh_receiver, fresh_sender, target};
use crate::{RECEIVER, SENDER, STEP, keep, within};

/// One run: its name, its request and the receiver's window, if it counts.
struct Run {
    name: String,
    request: TxFacts,
    window_ms: Option<u32>,
}

fn facts(
    fact: TxFact,
    to: TxFactTo,
    frames: u16,
    timeout: u16,
    aifsn: u8,
    contention_window: u16,
) -> TxFacts {
    TxFacts {
        fact,
        to,
        frames,
        length: 1_000,
        timeout,
        aifsn,
        contention_window,
    }
}

fn runs() -> Vec<Run> {
    let mut runs = vec![
        Run {
            name: "e1-released".to_owned(),
            request: facts(TxFact::Released, TxFactTo::Receiver, 500, 0x3ff, 2, 0),
            window_ms: Some(16_000),
        },
        Run {
            name: "e2-aborted-in-backoff".to_owned(),
            request: facts(
                TxFact::Aborted {
                    abort_after_micros: 1_000,
                },
                TxFactTo::Receiver,
                200,
                0x3ff,
                15,
                1023,
            ),
            window_ms: Some(10_000),
        },
        Run {
            name: "e2-aborted-at-once".to_owned(),
            request: facts(
                TxFact::Aborted {
                    abort_after_micros: 0,
                },
                TxFactTo::Receiver,
                200,
                0x3ff,
                2,
                0,
            ),
            window_ms: Some(10_000),
        },
    ];
    for timeout in [1_u16, 4, 16, 64, 256, 0x3ff, 0xfff] {
        runs.push(Run {
            name: format!("e3-silent-timeout-{timeout}"),
            request: facts(TxFact::Edge, TxFactTo::Silent, 20, timeout, 2, 0),
            window_ms: None,
        });
    }
    for timeout in [1_u16, 16, 256, 0xfff] {
        runs.push(Run {
            name: format!("e3-backoff-timeout-{timeout}"),
            request: facts(TxFact::Edge, TxFactTo::Receiver, 20, timeout, 15, 1023),
            window_ms: None,
        });
    }
    runs
}

/// The sender's bound for a run: its frames at the longest a frame may take.
fn bound(request: &TxFacts) -> std::time::Duration {
    let each = u64::from(service::TX_FACT_EDGE_MICROS)
        .saturating_add(u64::from(service::TX_FACT_WATCH_MICROS))
        .saturating_add(25_000);
    STEP.saturating_add(std::time::Duration::from_micros(
        each.saturating_mul(u64::from(request.frames)),
    ))
}

pub(crate) fn t699_facts(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    let mut failed = Vec::new();
    for run in runs() {
        let posted = cx.device(SENDER)?.post(run.request)?;
        let window = match run.window_ms {
            Some(millis) => Some(cx.device(RECEIVER)?.call(
                Window {
                    millis,
                    record: Record::Counts,
                },
                within(millis),
            )?),
            None => None,
        };
        let facted: TxFacted = cx.device(SENDER)?.wait(posted, bound(&run.request))?;
        let counts = match &window {
            Some(Windowed::Counted { counts, .. }) => Some(serde_json::json!({
                "sender": counts.sender,
                "singles": counts.singles,
                "patterns": counts.patterns,
                "mismatched": counts.mismatched,
                "lengths": counts.lengths,
                "foreign": counts.foreign,
            })),
            Some(other) => Some(serde_json::json!(format!("{other:?}"))),
            None => None,
        };
        keep(
            cx,
            SENDER,
            &format!("t699-{}", run.name),
            &serde_json::json!({
                "request": run.request,
                "facted": facted,
                "receiver": counts,
            }),
        );
        if !matches!(facted, TxFacted::Done(_)) {
            failed.push(format!("{}: {facted:?}", run.name));
            break;
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}
