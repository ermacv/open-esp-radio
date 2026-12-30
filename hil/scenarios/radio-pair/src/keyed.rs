//! The keyed check: the receiver's pairwise key in the sender's key entry
//! four and a group key in its entry zero, as a joined station holds them,
//! then open and protected singles alternately, every second protected frame
//! kept once and sent again with Retry, the sender comparing every byte of
//! its transmit buffers after every transmission. The open frames select key
//! entry zero, where the group's key lies: the receiver must find each
//! acknowledged one in clear, its body the sender's pattern.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{self as service, Keyed, KeyedSent};

use crate::figures::window;
use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::{RECEIVER, SENDER, STEP, keep};

/// Each kind's frames, and their length: the protected frame's CCMP
/// header and MIC still fit the sender's buffer.
const FRAMES: u16 = 200;
/// The protected frames the sender keeps once and sends again: every
/// even one of [`FRAMES`].
const KEPT: u16 = FRAMES / 2 + FRAMES % 2;
const LENGTH: u16 = 1_000;
/// The window that outlasts the frames: six hundred transmissions of
/// about 1.6 ms at 6 Mb/s, and the sender's waits between them.
const WINDOW_MS: u32 = 8_000;

/// The keyed check.
pub(crate) fn keyed(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    let posted = cx.device(SENDER)?.post(Keyed {
        frames: FRAMES,
        length: LENGTH,
    })?;
    let (counts, _, foreign) = window(cx, WINDOW_MS)?;
    let sent: KeyedSent = cx.device(SENDER)?.wait(
        posted,
        STEP.saturating_add(std::time::Duration::from_millis(
            u64::from(WINDOW_MS).saturating_mul(2),
        )),
    )?;
    stop_receiver(cx)?;
    let failed = verdict(&sent, &counts);
    keep(
        cx,
        RECEIVER,
        "keyed",
        &serde_json::json!({
            "sent": sent,
            "window": counts,
            "foreign": foreign,
            "failed": failed,
        }),
    );
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// The check's verdict: no byte changed, no anomaly, every frame sent and
/// every second protected one again, each kept one marked Retry once, no
/// end but an ACK or its timeout, some protected frames acknowledged, and
/// every acknowledged open frame given in clear.
fn verdict(sent: &KeyedSent, counts: &service::Counts) -> Vec<String> {
    let KeyedSent::Sent {
        open,
        keyed,
        changed,
        first_changed,
        retries,
        raised,
    } = *sent
    else {
        return vec![format!("sender: keyed: {sent:?}")];
    };
    let mut failed = Vec::new();
    if changed != 0 {
        failed.push(format!(
            "{changed} bytes of the transmit buffers changed, the first {first_changed:?}"
        ));
    }
    if raised != 0 {
        failed.push(format!("{raised} anomalies"));
    }
    let kept = KEPT;
    if open.frames != FRAMES || open.again != 0 {
        failed.push(format!("open frames {open:?}, {FRAMES} each once"));
    }
    if keyed.frames != FRAMES || keyed.again != kept {
        failed.push(format!(
            "protected frames {keyed:?}, {FRAMES} and {kept} again"
        ));
    }
    if retries != kept {
        failed.push(format!("{retries} Retry bits set, {kept} frames kept"));
    }
    if open.other != 0 || keyed.other != 0 {
        failed.push(format!(
            "ends other than an ACK or its timeout: open {}, protected {}",
            open.other, keyed.other
        ));
    }
    if keyed.acknowledged == 0 {
        failed.push("no protected frame acknowledged".to_owned());
    }
    if counts.patterns != u32::from(open.acknowledged) {
        failed.push(format!(
            "{} of the sender's frames given in clear, {} open ones acknowledged",
            counts.patterns, open.acknowledged
        ));
    }
    if counts.indications != 0 {
        failed.push(format!("{} receive anomalies", counts.indications));
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ends(frames: u16, again: u16, acknowledged: u16) -> service::KindEnds {
        service::KindEnds {
            frames,
            again,
            acknowledged,
            ack_timeouts: 0,
            other: 0,
        }
    }

    fn sent(changed: u32) -> KeyedSent {
        KeyedSent::Sent {
            open: ends(FRAMES, 0, FRAMES),
            keyed: ends(FRAMES, FRAMES / 2, FRAMES + FRAMES / 2),
            changed,
            first_changed: None,
            retries: FRAMES / 2,
            raised: 0,
        }
    }

    fn counts(patterns: u32) -> service::Counts {
        service::Counts {
            patterns,
            ..service::Counts::default()
        }
    }

    #[test]
    fn a_clean_run_passes() {
        assert_eq!(
            verdict(&sent(0), &counts(u32::from(FRAMES))),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_changed_byte_fails() {
        let failed = verdict(&sent(1), &counts(u32::from(FRAMES)));
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].starts_with("1 bytes"), "{failed:?}");
    }

    #[test]
    fn an_open_frame_not_given_in_clear_fails() {
        let failed = verdict(&sent(0), &counts(u32::from(FRAMES) - 1));
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].contains("given in clear"), "{failed:?}");
    }

    #[test]
    fn a_refused_check_fails() {
        let failed = verdict(
            &KeyedSent::Refused(service::Refusal::NoReceiver),
            &counts(0),
        );
        assert_eq!(failed.len(), 1, "{failed:?}");
    }
}
