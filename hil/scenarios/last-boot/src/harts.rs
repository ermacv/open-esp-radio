//! The harts taken to the crystal, their PLL off, and brought back, twice.

use std::time::Duration;

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_last_boot::{AskGates, AskHarts, Gate, HartsClock, Root, Stands};

use crate::gates::{Turn, expected, turned};

/// The bound of an answer.
const ANSWER: Duration = Duration::from_secs(5);

/// What the harts count in a millisecond, by the crystal and by their PLL.
const BY_THE_CRYSTAL: u32 = 40_000;
const BY_THE_PLL: u32 = 320_000;

/// The program goes on by the crystal and behind it, on the same boot, and comes back to the
/// clock that its bootstrap set up; the second turn is as the first.
pub fn go_to_the_crystal_and_back(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let boot = cx.boot()?.boot_id;
    let gates = cx.call(AskGates, ANSWER)?;
    let set_up = cx.call(AskHarts, ANSWER)?;
    cx.measure(
        "found",
        serde_json::json!({ "gates": gates, "harts": set_up }),
    );
    let mut differ = Vec::new();
    differ.extend(differs("found", set_up, BY_THE_PLL, set_up));
    if set_up.root != Root::CpuPll {
        differ.push(format!("found: the root is {:?}", set_up.root));
    }
    for turn in ["first", "second"] {
        let Turn {
            answers,
            behind,
            reached,
            opened,
            asked: under,
        } = turned(cx, Gate::CpuPll, |cx| cx.call(AskHarts, ANSWER))?;
        let back = cx.call(AskHarts, ANSWER)?;
        cx.measure(
            turn,
            serde_json::json!({
                "answers": answers,
                "answers_behind": behind,
                "gates": reached,
                "harts": under,
                "gates_behind": opened,
                "harts_behind": back,
            }),
        );
        let (shut, open) = expected(Gate::CpuPll, gates);
        if (reached, opened) != (shut, open) {
            differ.push(format!("{turn}: the gates read {reached:?} and {opened:?}"));
        }
        differ.extend(differs(
            &format!("{turn}, by the crystal"),
            under,
            BY_THE_CRYSTAL,
            on_the_crystal(set_up),
        ));
        differ.extend(differs(&format!("{turn}, back"), back, BY_THE_PLL, set_up));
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

/// The clock as the take-down leaves it: the reset's dividers, which are those of 320 MHz too,
/// the PLL's pair kept, and nothing of the PLL on.
fn on_the_crystal(set_up: HartsClock) -> HartsClock {
    HartsClock {
        root: Root::Crystal,
        dividers: [0, 1, 2, 1],
        pll: [Stands::Shut; 3],
        ..set_up
    }
}

/// How `read` is not at `rate` with the words of `wanted`: a hundredth of the rate is let pass, the
/// loop's own end.
fn differs(when: &str, read: HartsClock, rate: u32, wanted: HartsClock) -> Option<String> {
    let words = HartsClock {
        cycles_per_ms: wanted.cycles_per_ms,
        ..read
    };
    let near = read.cycles_per_ms.abs_diff(rate) <= rate / 100;
    (words != wanted || !near).then(|| format!("{when}: {read:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SET_UP: HartsClock = HartsClock {
        cycles_per_ms: 320_100,
        root: Root::CpuPll,
        dividers: [0, 1, 2, 1],
        pair: [8, 1],
        pll: [Stands::Open; 3],
        trouble: None,
    };

    #[test]
    fn a_rate_a_word_or_a_trouble_that_is_not_the_wanted_one_is_told() {
        let rate = |cycles_per_ms| HartsClock {
            cycles_per_ms,
            ..SET_UP
        };
        assert_eq!(differs("", rate(317_000), BY_THE_PLL, SET_UP), None);
        assert!(differs("", rate(316_000), BY_THE_PLL, SET_UP).is_some());
        assert!(differs("", rate(40_000), BY_THE_PLL, SET_UP).is_some());
        let crystal = on_the_crystal(rate(40_010));
        assert_eq!(
            differs("", crystal, BY_THE_CRYSTAL, on_the_crystal(SET_UP)),
            None
        );
        for wrong in [
            HartsClock {
                pll: [Stands::Shut, Stands::Open, Stands::Shut],
                ..crystal
            },
            HartsClock {
                root: Root::CpuPll,
                ..crystal
            },
            HartsClock {
                trouble: Some(oer_hil_services_last_boot::Trouble::Down),
                ..crystal
            },
        ] {
            assert!(differs("", wrong, BY_THE_CRYSTAL, on_the_crystal(SET_UP)).is_some());
        }
    }
}
