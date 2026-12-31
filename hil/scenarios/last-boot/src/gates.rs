//! The gates that a start leaves open, shut one at a time under the running console.

use std::time::{Duration, Instant};

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_last_boot::{AskGates, Drives, Gate, Gates, SHUT_FOR_MS, Shut, Stands};

/// The bound of an answer.
const ANSWER: Duration = Duration::from_secs(5);
/// The bound of a gate's shutting, and of its opening behind that.
const TURNS: Duration = Duration::from_millis(SHUT_FOR_MS as u64 + 5_000);
/// How long the console is asked on behind the gate: past the time in which it is gone if it was
/// killed late, and past what the program waits to hear.
const BEHIND: Duration = Duration::from_millis(SHUT_FOR_MS as u64 + 1_000);

/// With each gate shut the console answers without a pause, on the same boot, and so it does
/// behind it. Every gate is measured before any is judged.
pub fn are_shut_alone(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let boot = cx.boot()?.boot_id;
    let found = cx.call(AskGates, ANSWER)?;
    cx.measure("found", serde_json::to_value(found).unwrap_or_default());
    let mut differ = Vec::new();
    let mut before = found;
    for gate in [Gate::BusMonitor, Gate::Reference160, Gate::Reference240] {
        cx.call(Shut(gate), ANSWER)?;
        let (_, reached) = asked_until(cx, |gates| gates.shut.is_some())?;
        let (answers, opened) = asked_until(cx, |gates| gates.shut.is_none())?;
        let behind = Instant::now();
        let mut later = 0_u32;
        while behind.elapsed() < BEHIND {
            cx.call(AskGates, ANSWER)?;
            later = later.saturating_add(1);
        }
        cx.measure(
            format!("{gate:?}"),
            serde_json::json!({
                "shut": reached,
                "answers": answers,
                "opened": opened,
                "answers_behind": later,
            }),
        );
        let (shut, open) = expected(gate, before);
        if (reached, opened) != (shut, open) {
            differ.push(format!(
                "{gate:?}: expected {shut:?} and {open:?}, read {reached:?} and {opened:?}"
            ));
        }
        before = opened;
    }
    if cx.boot()?.boot_id != boot {
        differ.push("the program began anew".into());
    }
    if differ.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(differ.join("; ")))
    }
}

/// How the gates stand while `gate` is shut, and behind that, where they stood as `before`.
fn expected(gate: Gate, before: Gates) -> (Gates, Gates) {
    let shut = Some(gate);
    match gate {
        Gate::BusMonitor => (
            Gates {
                shut,
                monitor: [Stands::Shut; 2],
                ..before
            },
            before,
        ),
        // The loop that runs from it is down for the rest of the program.
        Gate::Reference160 => {
            let open = Gates {
                voltage: Drives::Register,
                ..before
            };
            (
                Gates {
                    shut,
                    reference_160m: Stands::Shut,
                    ..open
                },
                open,
            )
        }
        // Who runs from it next opens it.
        Gate::Reference240 => {
            let closed = Gates {
                reference_240m: Stands::Shut,
                ..before
            };
            (Gates { shut, ..closed }, closed)
        }
    }
}

/// Ask without a pause until the answer is `wanted`: how many came, and the last of them.
fn asked_until(cx: &mut Cx<'_>, wanted: impl Fn(&Gates) -> bool) -> Result<(u32, Gates), Failure> {
    let began = Instant::now();
    let mut answers = 0_u32;
    loop {
        let gates = cx.call(AskGates, ANSWER)?;
        answers = answers.saturating_add(1);
        if wanted(&gates) {
            return Ok((answers, gates));
        }
        if began.elapsed() > TURNS {
            return Err(Failure::Fail(format!("the gates stay {gates:?}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each gate moves its own fact alone, and the two that have a holder behind it open again.
    #[test]
    fn a_gate_is_shut_alone() {
        let before = Gates {
            shut: None,
            reference_160m: Stands::Open,
            reference_240m: Stands::Open,
            monitor: [Stands::Open; 2],
            voltage: Drives::Loop,
        };
        let stand = |gates: Gates| {
            (
                gates.monitor,
                gates.reference_160m,
                gates.reference_240m,
                gates.voltage,
            )
        };
        let (open, shut) = (Stands::Open, Stands::Shut);
        let (during, behind) = expected(Gate::BusMonitor, before);
        assert_eq!(stand(during), ([shut; 2], open, open, Drives::Loop));
        assert_eq!(behind, before);
        let (during, behind) = expected(Gate::Reference160, before);
        assert_eq!(stand(during), ([open; 2], shut, open, Drives::Register));
        assert_eq!(stand(behind), ([open; 2], open, open, Drives::Register));
        let (during, behind) = expected(Gate::Reference240, before);
        assert_eq!(stand(during), ([open; 2], open, shut, Drives::Loop));
        assert_eq!((stand(behind), behind.shut), (stand(during), None));
    }
}
