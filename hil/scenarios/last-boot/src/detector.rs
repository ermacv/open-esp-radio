//! Does the power glitch's detector reset the chip? Its threshold is moved until it does.

use std::time::Duration;

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_last_boot::{AskStands, End, Move, Stands, Way};
use oer_protocols_hil_protocol::GetBootStatus;

use crate::{ANSWER, POWER_ON};

const LOOKED: Duration = Duration::from_millis(900);
/// The power bit of each part in byte 10, and its threshold: the byte and the shift.
const PARTS: [(&str, u8, u8, u32); 4] = [
    ("perif", 0, 11, 0),
    ("vddpst", 1, 11, 4),
    ("pllbb", 2, 12, 0),
    ("pll", 3, 12, 4),
];

fn low(byte: u16) -> u8 {
    byte.to_le_bytes()[0]
}

fn stands(cx: &mut Cx<'_>, name: &str) -> Result<Stands, Failure> {
    let at = cx.call(AskStands, ANSWER)?;
    cx.measure(name, serde_json::json!(format!("{at:x?}")));
    Ok(at)
}

/// The cause of the reset that the step made, or none.
fn moved(cx: &mut Cx<'_>, step: Move) -> Result<Option<u8>, Failure> {
    cx.call(End(Way::Detector(step)), ANSWER)?;
    if cx.leaves_its_boot(LOOKED).is_err() {
        return Ok(None);
    }
    cx.follow_restart()?;
    let told = cx.call(GetBootStatus, ANSWER)?;
    cx.measure("reset", serde_json::json!({"by": format!("{step:?}"), "cause": told.raw_reset_reason, "reason": format!("{:?}", told.reset_reason), "stood": format!("{:x?}", told.stood), "end": format!("{:?}", told.end)}));
    Ok(Some(told.raw_reset_reason))
}

fn cut(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.power_cycle()?;
    let told = cx.call(GetBootStatus, ANSWER)?;
    if told.raw_reset_reason == POWER_ON {
        Ok(())
    } else {
        Err(Failure::Fail(format!(
            "the port did not cut the power: {told:?}"
        )))
    }
}

fn quiet(cx: &mut Cx<'_>, step: Move) -> Result<(), Failure> {
    match moved(cx, step)? {
        None => Ok(()),
        Some(cause) => Err(Failure::Fail(format!(
            "{step:?} reset the chip: {cause:#x}"
        ))),
    }
}

fn threshold(at: &Stands, part: usize, to: u8) -> Move {
    let (_, _, byte, shift) = PARTS[part];
    let was = low(if byte == 11 { at.low } else { at.high });
    Move::Byte(byte, was & !(7 << shift) | to << shift)
}

pub fn fires(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let result = measured(cx);
    // Whatever came of it, the board is left behind a cut of its power.
    let end = cut(cx);
    cx.measure("cut-at-the-end", serde_json::json!(end.is_ok()));
    result.and(end)
}

fn measured(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cut(cx)?;
    stands(cx, "as-started")?;
    quiet(cx, Move::AsTheLoader)?;
    let first = stands(cx, "as-the-loader")?;
    let mut fired = None;
    'found: for mode in [0_u8, 1 << 5] {
        if mode != 0 {
            quiet(cx, threshold(&first, 1, low(first.low) >> 4 & 7))?;
            if let Some(cause) = moved(cx, Move::Byte(10, low(first.control) ^ mode))? {
                fired = Some((mode, low(first.low) >> 4 & 7, cause));
                break 'found;
            }
        }
        for to in (0..8).rev() {
            let cause = moved(cx, threshold(&first, 1, to))?;
            cx.measure(
                format!("vddpst-mode-{}-threshold-{to}", mode >> 5),
                serde_json::json!(cause),
            );
            if let Some(cause) = cause {
                fired = Some((mode, to, cause));
                break 'found;
            }
        }
    }
    stands(cx, "behind-the-search")?;
    let Some((mode, to, cause)) = fired else {
        return Err(Failure::Fail(
            "no threshold in either mode reset the chip".into(),
        ));
    };
    cx.measure(
        "fired",
        serde_json::json!({"mode": mode >> 5, "threshold": to, "cause": cause}),
    );
    // The same step with no reset enabled, and then the enable alone; and each part by each enable.
    for (part, (name, power, ..)) in PARTS.into_iter().enumerate() {
        let mut arranged = false;
        for enable in 0..4_u8 {
            if !arranged {
                cut(cx)?;
                quiet(cx, Move::AsTheLoader)?;
                quiet(cx, Move::Resets(0))?;
                let control = low(first.control) & 0xf0 | 1 << power;
                let mode = if mode == 0 { 0 } else { 1 << (4 + power) };
                quiet(cx, Move::Byte(10, control ^ mode))?;
                quiet(cx, threshold(&first, part, to))?;
                stands(cx, name)?;
            }
            let cause = moved(cx, Move::Resets(1 << enable))?;
            cx.measure(format!("{name}-enable-{enable}"), serde_json::json!(cause));
            arranged = cause.is_none();
        }
    }
    Ok(())
}
