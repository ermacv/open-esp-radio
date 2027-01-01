//! MEASURE: one start whose bootstrap takes the PSRAM away for half a second and brings it back, before the
//! image is copied into it. Everything is measured before it is judged. A board that stays silent for forty
//! seconds has its port switched off and on.

use std::time::{Duration, Instant};

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_last_boot::{AskSeen, End, Seen, Way};
use oer_protocols_hil_protocol::GetBootStatus;

/// The bound of an answer.
const ANSWER: Duration = Duration::from_secs(5);
/// How long a board may stay silent before its port is cut.
const SILENT: Duration = Duration::from_secs(40);

/// The words of the PSRAM, 16 MiB.
const WORDS: u32 = 4 << 20;

/// The start before by the PSRAM's half sleep: the content is kept.
pub fn goes_to_half_sleep_and_back(cx: &mut Cx<'_>) -> Result<(), Failure> {
    one(cx, Way::PsramHalfSleep)
}

/// By the whole way down, its supply cut behind the pads' words.
pub fn goes_off_and_back(cx: &mut Cx<'_>) -> Result<(), Failure> {
    one(cx, Way::PsramCut)
}

fn one(cx: &mut Cx<'_>, way: Way) -> Result<(), Failure> {
    cx.power_cycle()?;
    let fresh = cx.call(AskSeen, ANSWER)?;
    cx.measure("before", serde_json::to_value(fresh).unwrap_or_default());
    cx.call(End(way), ANSWER)?;
    cx.leaves_its_boot(ANSWER)?;
    let lost = Instant::now();
    while let Err(why) = cx
        .follow_restart_unread(Duration::from_secs(5))
        .map(|_boot| ())
    {
        if lost.elapsed() > SILENT {
            let cut = match cx.power_cycle() {
                Ok(_) => "the board answers behind a cut of its power".into(),
                Err(dark) => format!("nor behind a cut of its power: {dark:?}"),
            };
            return Err(Failure::Fail(format!("silent: {why:?}; {cut}")));
        }
    }
    let back = lost.elapsed();
    let told = cx.call(GetBootStatus, ANSWER)?;
    let seen = cx.call(AskSeen, ANSWER)?;
    cx.measure(
        "the-start",
        serde_json::json!({
            "back_after_ms": back.as_millis(),
            "cause": told.raw_reset_reason,
            "end": format!("{:?}", told.end),
            "starts": told.starts,
            "seen": seen,
        }),
    );
    // A usual start behind it is as any other.
    crate::end(cx, Way::Restart)?;
    let usual = cx.call(GetBootStatus, ANSWER)?;
    cx.measure(
        "a-usual-start-behind-it",
        serde_json::json!({ "cause": usual.raw_reset_reason, "starts": usual.starts }),
    );
    let mut differ = wrong(way, seen);
    for (when, status) in [("the start", &told), ("the one behind it", &usual)] {
        if status.raw_reset_reason != crate::SOFTWARE {
            differ.push(format!(
                "{when}: its cause is {:#04x}",
                status.raw_reset_reason
            ));
        }
    }
    if differ.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(differ.join("; ")))
    }
}

/// What of the words is not as the note says that it is.
fn wrong(way: Way, Seen(seen): Seen) -> Vec<String> {
    let [
        Some(reached),
        Some(old),
        Some(new),
        Some(_first),
        Some(modes),
        Some(pads),
        Some(_times),
        Some(points),
        Some(modes_after),
    ] = seen
    else {
        return vec![format!("the bootstrap left no whole record: {seen:x?}")];
    };
    let mut wrong = Vec::new();
    let mut want = |what: &str, holds: bool, is: u32| {
        if !holds {
            wrong.push(format!("{what}: {is:#x}"));
        }
    };
    let [held, at_rest, strobe, _] = pads.to_le_bytes();
    // MR5 and MR7, which the pairs' second octets may reach, are told and not judged.
    let [before, ..] = modes.to_le_bytes();
    let [after, _, sleep, _] = modes_after.to_le_bytes();
    let [was, is, first, last] = points.to_le_bytes();
    if way == Way::PsramCut {
        want("the run's end", reached == 0x214, reached);
        want(
            "the pads at rest",
            (held, at_rest, strobe) == (0, 11, 0),
            pads,
        );
        // Without its supply the array forgets: words that fit by chance are few.
        want("the old pattern is gone", old > WORDS / 2, old);
    } else {
        want("the run's end", reached == 0x113, reached);
        want("the pads held", held == 11, pads);
        want("the old pattern is kept", old == 0, old);
    }
    want("the new pattern", new == 0, new);
    want("MR4 awake, before", before == 0x60, modes);
    want("MR4 awake, after", after == 0x60, modes_after);
    want("MR6 behind the way back", sleep >> 4 != 0xf, modes_after);
    want(
        "the read point",
        was.abs_diff(is) <= 1 && first <= is && is <= last,
        points,
    );
    wrong
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_pattern_is_right_for_the_sleep_and_wrong_for_the_cut() {
        let slept = [
            0x113,
            0,
            0,
            u32::MAX,
            0x0560,
            0x1_000b,
            0,
            0x160a_0f0f,
            0x60,
        ];
        assert!(wrong(Way::PsramHalfSleep, Seen(slept.map(Some))).is_empty());
        let cut = [0x214, WORDS - 3, 0, 0, 0x0560, 0x0b00, 0, 0x160a_0f0f, 0x60];
        assert!(wrong(Way::PsramCut, Seen(cut.map(Some))).is_empty());
        let kept = [0x214, 0, 0, u32::MAX, 0x0560, 0x0b00, 0, 0x160a_0f0f, 0x60];
        assert_eq!(wrong(Way::PsramCut, Seen(kept.map(Some))).len(), 1);
        assert_eq!(wrong(Way::PsramCut, Seen([None; 9])).len(), 1);
    }
}
