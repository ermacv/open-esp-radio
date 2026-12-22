//! `move` (`tasks/717`, PR 2): the receiver's channel moved away and home
//! under the sender's frames, with its ring up: the MAC quiet, two tunes,
//! the MAC running again. Then one turn, and the words of the MAC's block that
//! the vendor's stop takes back and ours leaves to the block's reset.

use oer_hil_services_radio_pair::{
    Burst, Move, Moved, Rate, Record, ResetWords, ResetWordsRead, To, Turn, TurnKind, Turned,
    Window, Windowed,
};
use oer_tools_hil_harness::{Cx, Failure};

use crate::first_frame::{fresh_sender, target};
use crate::ring_full::burst_bound;
use crate::take_down::{fresh_receiver, traffic};
use crate::{RECEIVER, SENDER, STEP, keep, within};

/// The batches, each under one burst of the sender's, and the moves of each.
const BATCHES: usize = 10;
const MOVES: usize = 20;
/// The receiver's window before each move, which gives its ring's buffers
/// back, and the one after a batch, which empties it.
const BETWEEN_MS: u32 = 5;
const DRAIN_MS: u32 = 100;
/// The sender's frames under a batch, a gap between them, so that the burst
/// outlasts the batch's windows and moves: at least 2 ms a frame.
const FRAMES: u16 = 250;
const GAP_MICROS: u32 = 2_000;
const LENGTH: u16 = 1_000;
/// The turn's two windows.
const TURN_MS: u32 = 50;

/// The least, the median and the greatest of `spans`.
fn spread(mut spans: Vec<u32>) -> Option<[u32; 3]> {
    spans.sort_unstable();
    Some([
        *spans.first()?,
        *spans.get(spans.len() / 2)?,
        *spans.last()?,
    ])
}

/// The words after a stop's reset are those after the block's first.
fn as_after_a_reset(words: &ResetWordsRead) -> Result<(), String> {
    match words {
        ResetWordsRead::Read { first, reset, .. } if first == reset => Ok(()),
        other => Err(format!("the words the reset leaves: {other:?}")),
    }
}

pub(crate) fn move_channel(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let (receiver, _) = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let mut failed = Vec::new();
    let (mut quiet, mut deaf, mut heard) = (Vec::new(), Vec::new(), Vec::new());
    'batches: for batch in 0..BATCHES {
        let posted = cx.device(SENDER)?.post(Burst {
            to: To::Receiver { length: LENGTH },
            frames: FRAMES,
            gap_micros: GAP_MICROS,
            rate: Rate::Ofdm6M,
        })?;
        let mut patterns = 0_u32;
        let mut broken = None;
        for _ in 0..MOVES {
            if let Windowed::Counted { counts, .. } = window(cx, BETWEEN_MS)? {
                patterns = patterns.saturating_add(counts.patterns);
            }
            match cx.device(RECEIVER)?.call(Move, STEP)? {
                Moved::Moved {
                    quiet_cycles,
                    deaf_micros,
                } => {
                    quiet.push(quiet_cycles);
                    deaf.push(deaf_micros);
                }
                other => {
                    broken = Some(format!("batch {batch}: {other:?}"));
                    break;
                }
            }
        }
        let sent = cx.device(SENDER)?.wait(posted, burst_bound(FRAMES))?;
        if let Some(reason) = broken {
            failed.push(reason);
            break 'batches;
        }
        window(cx, DRAIN_MS)?;
        heard.push(serde_json::json!({ "between_moves": patterns, "sent": sent }));
        if patterns == 0 {
            failed.push(format!("batch {batch}: no frame came between its moves"));
        }
        if let Err(reason) = traffic(cx)? {
            failed.push(format!("batch {batch}: after it: {reason}"));
        }
    }
    let moves = quiet.len();
    keep(
        cx,
        RECEIVER,
        "move",
        &serde_json::json!({
            "moves": moves,
            "quiet_cycles": spread(quiet),
            "deaf_micros": spread(deaf),
            "batches": heard,
        }),
    );
    if failed.is_empty() {
        let turned = cx.device(RECEIVER)?.call(
            Turn {
                millis: TURN_MS,
                kind: TurnKind::Restart,
            },
            within(TURN_MS.saturating_mul(2)),
        )?;
        if !matches!(turned, Turned::Turned { .. }) {
            failed.push(format!("the turn: {turned:?}"));
        }
        let words = cx.device(RECEIVER)?.call(ResetWords, STEP)?;
        keep(cx, RECEIVER, "reset-words", &words);
        if let Err(reason) = as_after_a_reset(&words) {
            failed.push(reason);
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// One window of the receiver's, its counts alone.
fn window(cx: &mut Cx<'_>, millis: u32) -> Result<Windowed, Failure> {
    cx.device(RECEIVER)?.call(
        Window {
            millis,
            record: Record::Counts,
        },
        within(millis),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_hil_services_radio_pair::TakenBack;

    #[test]
    fn a_word_the_reset_does_not_leave_as_its_first_is_told() {
        let after = TakenBack::default();
        let ran = TakenBack {
            wifi_default: 3,
            set: 0b1,
            ..after
        };
        let read = |reset| ResetWordsRead::Read {
            first: after,
            running: ran,
            reset,
        };
        assert!(as_after_a_reset(&read(after)).is_ok());
        assert!(as_after_a_reset(&read(ran)).is_err());
        assert!(as_after_a_reset(&ResetWordsRead::NoTurn).is_err());
    }

    #[test]
    fn a_spread_is_the_least_the_median_and_the_greatest() {
        assert_eq!(spread(vec![5, 1, 9]), Some([1, 5, 9]));
        assert_eq!(spread(Vec::new()), None);
    }
}
