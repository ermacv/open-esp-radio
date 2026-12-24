//! The receive path's figures on the decided geometry: the receiver built
//! with `buffers-1664` (thirty-two descriptors of 1 664 octets, twenty-four
//! spares), the sender at its top rate, OFDM 54 Mb/s single Data frames of
//! 1 500 octets, each awaited. The keeper's polls and services are the
//! receiver's stamps ([`service::KeeperTimes`]); the waits are in its CPU's
//! cycles, read against its adopted rate.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    self as service, Burst, Bursted, Counters, HandOver, HandedOver, Rate, ReceiveCounters, Record,
    Seat, Stall, Stood, Stop, To, Window, Windowed,
};

use crate::first_frame::{fresh_receiver, fresh_sender, target};
use crate::ring_full::burst_bound;
use crate::{RECEIVER, SENDER, STEP, keep, within};

/// The frames, their length, and the window that outlasts them.
const FRAMES: u16 = 3_000;
const LENGTH: u16 = 1_500;
const WINDOW_MS: u32 = 12_000;
/// The stall of the control: the keeper held off while the frames come.
const STALL_MS: u32 = 100;
/// The window before the stall, and the one after it.
const BEFORE_STALL_MS: u32 = 500;
/// The longest a unit may wait, from the handler's stamp of its cause to the
/// keeper's service of it.
const WAIT_MICROS: u32 = 50;
/// Figure 3's control: the sender's silence, then `N` frames and `2N`,
/// each burst in a window that outlasts it.
const SILENT_MS: u32 = 1_000;
const N: u16 = 500;
const N_WINDOW_MS: u32 = 2_000;
/// How far the entries a frame of the two bursts may differ, in percent of
/// the larger.
const ENTRIES_SPREAD_PERCENT: u64 = 10;
/// The entries a frame are counted in thousandths.
const MILLI: u64 = 1_000;
/// The unacknowledged load: broadcast Probe Requests of the shortest
/// length at 6 Mb/s in a window that outlasts them, then the silence.
const PROBES: u16 = 500;
const PROBES_WINDOW_MS: u32 = 2_000;
const SILENCE_MS: u32 = 500;

/// The receiver's cycles of one microsecond, from its hand-over's answer.
fn cycles_per_micro(cx: &mut Cx<'_>) -> Result<u32, Failure> {
    match cx.device(RECEIVER)?.call(HandOver, STEP)? {
        HandedOver::Spans {
            cycles_per_micro, ..
        } => Ok(cycles_per_micro),
        other @ HandedOver::Refused(_) => {
            Err(Failure::Fail(format!("receiver: hand-over: {other:?}")))
        }
    }
}

/// The MAC's and the decoder's counters now: the run's ambient air beside
/// its figures.
pub(crate) fn mac(
    cx: &mut Cx<'_>,
) -> Result<(service::MacCounters, service::DecodeCounters), Failure> {
    match cx.device(RECEIVER)?.call(ReceiveCounters, STEP)? {
        Counters::Counted { mac, decode, .. } => Ok((mac, decode)),
        other @ (Counters::AtRest { .. } | Counters::Refused(_)) => {
            Err(Failure::Fail(format!("receiver: counters: {other:?}")))
        }
    }
}

/// A window of `millis`: its counts, the signal of the sender's single
/// units and the foreign units it named.
pub(crate) fn window(
    cx: &mut Cx<'_>,
    millis: u32,
) -> Result<(service::Counts, service::Signal, Vec<service::ForeignUnit>), Failure> {
    match cx.device(RECEIVER)?.call(
        Window {
            millis,
            record: Record::Counts,
        },
        within(millis),
    )? {
        Windowed::Counted {
            counts,
            signal,
            foreign,
            ..
        } => Ok((counts, signal, foreign.to_vec())),
        other => Err(Failure::Fail(format!("receiver: window: {other:?}"))),
    }
}

/// A window's signal as kept: the receiver's count, least, greatest and
/// sum, and the mean the host takes of them, in tenths of a dBm rounded
/// toward zero.
fn signal_record(signal: &service::Signal) -> serde_json::Value {
    match *signal {
        service::Signal::NoFrame => serde_json::json!({ "frames": 0 }),
        service::Signal::Seen {
            frames,
            least,
            greatest,
            sum,
        } => serde_json::json!({
            "frames": frames,
            "least": least,
            "greatest": greatest,
            "sum": sum,
            "mean_tenths_dbm": sum.saturating_mul(10).checked_div(i64::from(frames)),
        }),
    }
}

/// The receiver stopped: the keeper's record.
pub(crate) fn stopped(cx: &mut Cx<'_>) -> Result<service::KeeperRecord, Failure> {
    match cx.device(RECEIVER)?.call(Stop, STEP)? {
        service::Stopped::Stopped {
            keeper: Some(keeper),
            ..
        } => Ok(keeper),
        other => Err(Failure::Fail(format!("receiver: stop: {other:?}"))),
    }
}

/// The sender's frames at the top rate.
const TOP_RATE: Burst = Burst {
    to: To::Receiver { length: LENGTH },
    frames: FRAMES,
    gap_micros: 0,
    rate: Rate::Ofdm54M,
};

/// The frames the sender saw acknowledged.
fn acknowledged(frames: &Bursted) -> Result<u16, Failure> {
    match frames {
        Bursted::Sent { acknowledged, .. } => Ok(*acknowledged),
        other => Err(Failure::Fail(format!("sender: burst: {other:?}"))),
    }
}

/// The frames of the burst the sender ended, acknowledged or not.
fn ended(frames: &Bursted) -> Result<u16, Failure> {
    match frames {
        Bursted::Sent { ended, .. } => Ok(*ended),
        other => Err(Failure::Fail(format!("sender: burst: {other:?}"))),
    }
}

/// The verdict on the frames given: every frame the sender saw acknowledged
/// given once, each at 54 Mb/s, as singles, with no anomaly.
fn given(counts: &service::Counts, acknowledged: u16) -> Vec<String> {
    let mut failed = Vec::new();
    if counts.patterns != u32::from(acknowledged) {
        failed.push(format!(
            "{} of the sender's frames given, {acknowledged} acknowledged",
            counts.patterns
        ));
    }
    if counts.rates.ofdm_54m != counts.patterns
        || counts.rates.ofdm_6m != 0
        || counts.rates.other != 0
    {
        failed.push(format!(
            "the sender's frames not all at 54 Mb/s: {:?}",
            counts.rates
        ));
    }
    if counts.chains != 0 {
        failed.push(format!(
            "{} chains on the ring of 1 664-octet buffers",
            counts.chains
        ));
    }
    if counts.indications != 0 {
        failed.push(format!("{} anomalies", counts.indications));
    }
    failed
}

/// The ring full under the top rate's load, and the keeper's time a unit:
/// every acknowledged frame given at 54 Mb/s, `buffer_full` 0, no chain,
/// and no unit waited longer than [`WAIT_MICROS`].
pub(crate) fn top_rate_figures(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    let rate = cycles_per_micro(cx)?;
    let before = mac(cx)?;
    let posted = cx.device(SENDER)?.post(TOP_RATE)?;
    let (counts, signal, foreign) = window(cx, WINDOW_MS)?;
    let frames: Bursted = cx.device(SENDER)?.wait(posted, burst_bound(FRAMES))?;
    let after = mac(cx)?;
    let keeper = stopped(cx)?;
    let acknowledged = acknowledged(&frames)?;
    let full = after.0.buffer_full.wrapping_sub(before.0.buffer_full);
    let mut failed = given(&counts, acknowledged);
    if full != 0 {
        failed.push(format!("buffer_full rose by {full}"));
    }
    if counts.keeper.wait_longest > WAIT_MICROS.saturating_mul(rate) {
        failed.push(format!(
            "a unit waited {} cycles, above {WAIT_MICROS} µs at {rate} cycles a µs",
            counts.keeper.wait_longest
        ));
    }
    if keeper.joined != 0 {
        failed.push(format!("the keeper joined {} chains", keeper.joined));
    }
    keep(
        cx,
        RECEIVER,
        "top-rate",
        &serde_json::json!({
            "frames": frames,
            "window": counts,
            "signal": signal_record(&signal),
            "foreign": foreign,
            "mac_before": before,
            "mac_after": after,
            "buffer_full": full,
            "keeper": keeper,
            "cycles_per_micro": rate,
            "failed": failed,
        }),
    );
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// The control: the receiver's stall of [`STALL_MS`] under the same load.
/// The spares withheld, the ring fills: the MAC refuses addressed frames
/// on its tail and counts them in `last_unmatched_error`, which rises above
/// 0; some of the sender's frames go unacknowledged; the keeper's walk
/// stops for want of a spare (`no_spare` above 0); and every frame the
/// sender saw acknowledged is still given. `buffer_full` does not count
/// those refusals (`HW_RX_STALL_UNDER_LOAD_EXIT_20261119`), so it is kept
/// beside them and decides nothing. The rise is not compared with the
/// unacknowledged frames: the same record gives the two apart.
pub(crate) fn top_rate_stalled(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    let before = mac(cx)?;
    let posted = cx.device(SENDER)?.post(TOP_RATE)?;
    let (first, first_signal, _) = window(cx, BEFORE_STALL_MS)?;
    let stood = match cx
        .device(RECEIVER)?
        .call(Stall { millis: STALL_MS }, within(STALL_MS))?
    {
        Stood::Standing(standing) => standing,
        other @ Stood::Refused(_) => {
            return Err(Failure::Fail(format!("receiver: stall: {other:?}")));
        }
    };
    let (second, second_signal, foreign) = window(cx, WINDOW_MS)?;
    let frames: Bursted = cx.device(SENDER)?.wait(posted, burst_bound(FRAMES))?;
    let after = mac(cx)?;
    let keeper = stopped(cx)?;
    let acknowledged = acknowledged(&frames)?;
    let full = after.0.buffer_full.wrapping_sub(before.0.buffer_full);
    let unmatched = after
        .0
        .last_unmatched_error
        .wrapping_sub(before.0.last_unmatched_error);
    let unacknowledged = ended(&frames)?.saturating_sub(acknowledged);
    let mut both = second;
    both.patterns = first.patterns.saturating_add(second.patterns);
    both.chains = first.chains.saturating_add(second.chains);
    both.indications = first.indications.saturating_add(second.indications);
    both.rates = service::Rates {
        ofdm_6m: first.rates.ofdm_6m.saturating_add(second.rates.ofdm_6m),
        ofdm_54m: first.rates.ofdm_54m.saturating_add(second.rates.ofdm_54m),
        other: first.rates.other.saturating_add(second.rates.other),
    };
    let mut failed = given(&both, acknowledged);
    failed.extend(stalled(unmatched, unacknowledged, keeper.no_spare));
    keep(
        cx,
        RECEIVER,
        "top-rate-stalled",
        &serde_json::json!({
            "frames": frames,
            "before_stall": first,
            "signal_before_stall": signal_record(&first_signal),
            "standing": stood,
            "after_stall": second,
            "signal_after_stall": signal_record(&second_signal),
            "foreign": foreign,
            "mac_before": before,
            "mac_after": after,
            "buffer_full": full,
            "last_unmatched_error": unmatched,
            "unacknowledged": unacknowledged,
            "keeper": keeper,
            "failed": failed,
        }),
    );
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// The stall's own verdict: the MAC refused frames on the full ring's tail
/// (`unmatched`, the rise of `last_unmatched_error`), some of the sender's
/// went unacknowledged, and a service stopped for want of a spare.
fn stalled(unmatched: u16, unacknowledged: u16, no_spare: u32) -> Vec<String> {
    let mut failed = Vec::new();
    if unmatched == 0 {
        failed.push("last_unmatched_error did not rise under the stall".to_owned());
    }
    if unacknowledged == 0 {
        failed.push("no frame of the sender's went unacknowledged under the stall".to_owned());
    }
    if no_spare == 0 {
        failed.push("no service stopped for want of a spare".to_owned());
    }
    failed
}

/// The receiver's counters now, and the descriptors its ring holds done:
/// completed units no service has taken. The keeper answers the port's
/// question before its entry's service, so the ring is read as the
/// question found it.
fn counters_and_ring(
    cx: &mut Cx<'_>,
) -> Result<(service::MacCounters, service::DecodeCounters, u32), Failure> {
    match cx.device(RECEIVER)?.call(ReceiveCounters, STEP)? {
        Counters::Counted {
            mac,
            decode,
            ring: Some(ring),
            ..
        } => {
            let done = ring
                .seats
                .iter()
                .filter(|seat| matches!(seat, Seat::Done { .. }))
                .count();
            Ok((mac, decode, u32::try_from(done).unwrap_or(u32::MAX)))
        }
        other => Err(Failure::Fail(format!("receiver: counters: {other:?}"))),
    }
}

/// A window's handler entries a frame of the sender's, in thousandths, less
/// two entries for each foreign unit given in it.
fn entries_a_frame(counts: &service::Counts) -> Option<u64> {
    let own = counts
        .interrupts
        .entries
        .saturating_sub(counts.foreign.saturating_mul(2));
    u64::from(own)
        .saturating_mul(MILLI)
        .checked_div(u64::from(counts.patterns))
}

/// Figure 3 and its control: the sender silent for [`SILENT_MS`], the
/// handler's entries are the foreign units' alone; then [`N`] frames and
/// `2N`, and the entries a frame are the same in both, so the entries follow
/// the frames.
pub(crate) fn handler_entries(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    let (silent, _, silent_foreign) = window(cx, SILENT_MS)?;
    let mut failed = Vec::new();
    if silent.sender != 0 || silent.patterns != 0 || silent.group != 0 {
        failed.push(format!(
            "the silent second gave the sender's units: {} sender, {} patterns, {} group",
            silent.sender, silent.patterns, silent.group
        ));
    }
    // Two causes a unit at most, and one unit at the window's edge.
    let foreign_entries = silent.foreign.saturating_mul(2).saturating_add(2);
    if silent.interrupts.entries > foreign_entries {
        failed.push(format!(
            "{} entries in the silent second, above two for each of its {} foreign units",
            silent.interrupts.entries, silent.foreign
        ));
    }
    let mut bursts = Vec::new();
    for (frames, millis) in [
        (N, N_WINDOW_MS),
        (N.saturating_mul(2), N_WINDOW_MS.saturating_mul(2)),
    ] {
        let posted = cx.device(SENDER)?.post(Burst {
            to: To::Receiver { length: LENGTH },
            frames,
            gap_micros: 0,
            rate: Rate::Ofdm54M,
        })?;
        let (counts, signal, foreign) = window(cx, millis)?;
        let sent: Bursted = cx.device(SENDER)?.wait(posted, burst_bound(frames))?;
        failed.extend(given(&counts, acknowledged(&sent)?));
        bursts.push((
            frames,
            sent,
            counts,
            signal,
            foreign,
            entries_a_frame(&counts),
        ));
    }
    let a_frame: Vec<Option<u64>> = bursts.iter().map(|burst| burst.5).collect();
    match a_frame.as_slice() {
        [Some(first), Some(second)] => {
            let larger = (*first).max(*second);
            if *first < MILLI || *second < MILLI {
                failed.push(format!(
                    "fewer than one entry a frame: {first} and {second} thousandths"
                ));
            }
            if first.abs_diff(*second).saturating_mul(100)
                > larger.saturating_mul(ENTRIES_SPREAD_PERCENT)
            {
                failed.push(format!(
                    "the entries a frame differ: {first} thousandths for {N} frames, {second} for {}",
                    N.saturating_mul(2)
                ));
            }
        }
        _ => failed.push("a burst gave none of the sender's frames".to_owned()),
    }
    let keeper = stopped(cx)?;
    keep(
        cx,
        RECEIVER,
        "handler-entries",
        &serde_json::json!({
            "silent": silent,
            "silent_foreign": silent_foreign,
            "bursts": bursts.iter().map(|(frames, sent, counts, signal, foreign, a_frame)| serde_json::json!({
                "frames": frames,
                "sent": sent,
                "window": counts,
                "signal": signal_record(signal),
                "foreign": foreign,
                "entries_a_frame_thousandths": a_frame,
            })).collect::<Vec<_>>(),
            "keeper": keeper,
            "failed": failed,
        }),
    );
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// The unacknowledged load: [`PROBES`] broadcast Probe Requests, then
/// [`SILENCE_MS`] of silence. What it reads: the handler's causes for those
/// frames (entries with `RxSuccess`, entries with `Auxiliary` alone); the
/// units given against the MAC's count of frames stored (`mpdu`); and, at
/// the silence's end, the completed units the ring holds unserved. It
/// fails if a Probe Request's unit is given only in the silence's window
/// (later than the silence's start and the bound) or is left in the ring.
pub(crate) fn group_silence(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    let before = counters_and_ring(cx)?;
    let posted = cx.device(SENDER)?.post(Burst {
        to: To::ProbeRequest { length: 0 },
        frames: PROBES,
        gap_micros: 0,
        rate: Rate::Ofdm6M,
    })?;
    let (load, _, load_foreign) = window(cx, PROBES_WINDOW_MS)?;
    let sent: Bursted = cx.device(SENDER)?.wait(posted, burst_bound(PROBES))?;
    let (silence, _, silence_foreign) = window(cx, SILENCE_MS)?;
    let after = counters_and_ring(cx)?;
    let keeper = stopped(cx)?;
    let ended = match sent {
        Bursted::Sent { ended, .. } => ended,
        other => return Err(Failure::Fail(format!("sender: burst: {other:?}"))),
    };
    let given = load
        .singles
        .saturating_add(load.chains)
        .saturating_add(silence.singles)
        .saturating_add(silence.chains);
    let stored = after.0.mpdu.wrapping_sub(before.0.mpdu);
    let left = after.2;
    let mut failed = Vec::new();
    if load.group == 0 {
        failed.push(format!("none of the {ended} Probe Requests given"));
    }
    if silence.group != 0 {
        failed.push(format!(
            "{} Probe Requests given only in the silence",
            silence.group
        ));
    }
    if left != 0 {
        failed.push(format!(
            "{left} completed units left in the ring at the silence's end"
        ));
    }
    if load.indications != 0 || silence.indications != 0 {
        failed.push(format!(
            "{} anomalies",
            load.indications.saturating_add(silence.indications)
        ));
    }
    keep(
        cx,
        RECEIVER,
        "group-silence",
        &serde_json::json!({
            "sent": sent,
            "load": load,
            "load_foreign": load_foreign,
            "silence": silence,
            "silence_foreign": silence_foreign,
            "given": given,
            "stored": stored,
            "left": left,
            "mac_before": before.0,
            "mac_after": after.0,
            "decode_before": before.1,
            "decode_after": after.1,
            "left_before": before.2,
            "keeper": keeper,
            "failed": failed,
        }),
    );
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

#[cfg(test)]
mod tests {

    /// The mean is the sum in tenths of a dBm over the frames, rounded
    /// toward zero; a window without a unit keeps its count alone.
    #[test]
    fn the_signal_s_mean_is_kept_in_tenths_rounded_toward_zero() {
        let seen = |frames, sum| super::service::Signal::Seen {
            frames,
            least: -70,
            greatest: -40,
            sum,
        };
        // -167 over 3 frames is -55.67 dBm: -556 tenths, not -557 and not
        // -55 or -56 whole.
        let kept = super::signal_record(&seen(3, -167));
        assert_eq!(kept["mean_tenths_dbm"], serde_json::json!(-556));
        assert_eq!(kept["frames"], serde_json::json!(3));
        assert_eq!(kept["sum"], serde_json::json!(-167));
        assert_eq!(kept["least"], serde_json::json!(-70));
        assert_eq!(kept["greatest"], serde_json::json!(-40));
        // An exact mean.
        assert_eq!(
            super::signal_record(&seen(2, -100))["mean_tenths_dbm"],
            serde_json::json!(-500)
        );
        assert_eq!(
            super::signal_record(&super::service::Signal::NoFrame),
            serde_json::json!({ "frames": 0 })
        );
    }
    use super::stalled;

    #[test]
    fn the_stall_passes_on_refusals_unacknowledged_frames_and_a_spare_wanted() {
        // Session 1's first run: 452 refusals, 452 unacknowledged, 127
        // services stopped; the rise need not equal the unacknowledged.
        assert!(stalled(452, 452, 127).is_empty());
        assert!(stalled(400, 452, 1).is_empty());
        assert_eq!(stalled(0, 452, 127).len(), 1, "no refusal counted");
        assert_eq!(stalled(452, 0, 127).len(), 1, "every frame acknowledged");
        assert_eq!(stalled(452, 452, 0).len(), 1, "no spare wanted");
        assert_eq!(stalled(0, 0, 0).len(), 3);
    }
}
