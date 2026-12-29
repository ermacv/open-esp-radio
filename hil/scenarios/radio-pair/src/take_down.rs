//! `take-down`: the PHY's
//! take-down on the receiver, from RF open, from RF closed and after a
//! registration let go at moments spread over its healthy length; each followed by the words read after it against the
//! first take-down's (one known image), a registration again and traffic.
//! The image may differ from the run's first cold snapshot (a true one
//! only after a power cycle) only in a named set. Then
//! `warm-reset`: resets with the radio up, each
//! followed to its new boot and judged by the registration after it and
//! its traffic; the new boot's cold words against the run's first cold are
//! a record. Every registration's polls and time are kept as a record.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    self as service, BringUp, BroughtUp, Burst, Bursted, Expect, Expecting, Item, PowerPoint, Rate,
    Record, Resetting, TakeDown, TakeDownKind, TakenDown, To, Value, WarmReset, WarmResetKind,
    Window, Windowed, Written,
};

use crate::first_frame::{fresh_sender, target};
use crate::ring_full::{burst_bound, told, went_on};
use crate::{
    BRING_UP, FIRST_COLD, RECEIVER, SENDER, STEP, Snapshot, differ, keep, snapshot, within,
};

/// Each kind's runs, and the moments a let-go registration is swept over.
const RUNS: u32 = 10;
const MOMENTS: u32 = 10;
/// The traffic after each registration: as `ring-full`'s window.
const WINDOW_MS: u32 = 500;
const FRAMES: u16 = 200;
const LENGTH: u16 = 100;
/// The resets with the radio up, and the cause that hart 0 reads after each: three by the
/// software; the hang of a start after a start that was well, which the watchdog ends by its
/// narrow reset, of the harts' system alone; and the hang of the start that came of that one,
/// which it ends by its wide reset (`reset_causes::hang_reset`).
const RESETS: [(WarmResetKind, u32); 5] = [
    (WarmResetKind::Software, 0x03),
    (WarmResetKind::Software, 0x03),
    (WarmResetKind::Software, 0x03),
    (WarmResetKind::Watchdog, 0x09),
    (WarmResetKind::Watchdog, 0x10),
];

/// The bits of a word the take-down may leave other than the run's first
/// cold snapshot has them: a named set.
/// SOURCE: `soc/espressif/esp32s31/registers/types/modem-syscon.toml`
/// (`WIFI_BB_CFG.BITS_11_13_OPAQUE`, bits 13:11, the AGC update mode: the
/// registration's configuration).
const AGC_UPDATE_MODE: u32 = 0b111 << 11;
/// SOURCE: `soc/espressif/esp32s31/registers/types/hp-sys-clkrst.toml`
/// (`MODEM_CTRL0.REG_MODEM_CLK_EN`, bit 0: the modem's bus clock, off at
/// rest).
const MODEM_BUS_CLOCK: u32 = 1;
/// SOURCE: `soc/espressif/esp32s31/registers/types/modem-lpcon.toml`
/// (`CLK_CONF.CLK_I2C_MST_EN`, bit 2: the analog-I2C master's gate, closed
/// at rest).
const I2C_MASTER_GATE: u32 = 1 << 2;
/// SOURCE: `soc/espressif/esp32s31/registers/types/modem-syscon.toml`
/// (`CLK_CONF.CLK_I2C_MST_SEL_160M`, bit 12: the analog-I2C master's source
/// select, at its reset value at rest).
const I2C_MASTER_SOURCE: u32 = 1 << 12;

/// The image's words that differ from the run's first cold snapshot
/// outside the named set: `PMU.ANA_PERI_PWR_CTRL` zero, the AGC update
/// mode's bits of `WIFI_BB_CFG`, and kind 2 off (the modem's bus clock, the
/// analog-I2C master's gate and its source select). Each with the cold
/// reading.
fn unexpected(image: &[service::Reading], cold: &[service::Reading]) -> Vec<String> {
    image
        .iter()
        .filter_map(|reading| {
            let other = cold
                .iter()
                .find(|other| other.item == reading.item && other.index == reading.index)?;
            if other.value == reading.value {
                return None;
            }
            let allowed = match (reading.item, reading.value, other.value) {
                (Item::PmuAnaPeriPwrCtrl, Value::Word(0), _) => true,
                (Item::ModemSysconWifiBbCfg, Value::Word(now), Value::Word(cold)) => {
                    (now ^ cold) & !AGC_UPDATE_MODE == 0
                }
                (Item::HpSysClkrstModemCtrl0, Value::Word(now), Value::Word(cold)) => {
                    (now ^ cold) & !MODEM_BUS_CLOCK == 0 && now & MODEM_BUS_CLOCK == 0
                }
                (Item::ModemLpconClkConf, Value::Word(now), Value::Word(cold)) => {
                    (now ^ cold) & !I2C_MASTER_GATE == 0 && now & I2C_MASTER_GATE == 0
                }
                (Item::ModemSysconClkConf, Value::Word(now), Value::Word(cold)) => {
                    (now ^ cold) & !I2C_MASTER_SOURCE == 0 && now & I2C_MASTER_SOURCE == 0
                }
                _ => false,
            };
            (!allowed).then(|| format!("{reading:?} against cold {other:?}"))
        })
        .collect()
}

/// The `moment`-th of [`MOMENTS`] polls spread over an operation of
/// `polls` polls: from its first poll to its last but one.
fn moment(polls: u32, moment: u32) -> u32 {
    let at = u64::from(polls.max(1))
        .saturating_mul(u64::from(moment.saturating_add(1)))
        .checked_div(u64::from(MOMENTS.saturating_add(1)))
        .unwrap_or(0);
    u32::try_from(at).unwrap_or(u32::MAX).max(1)
}

/// How a kind's take-down is judged: the close's analog control written by
/// the healthy ends, only reported after a registration let go; the words
/// after it equal the first take-down's in every kind.
fn judged(kind: TakeDownKind, taken: &TakenDown, differ: usize) -> Result<(), String> {
    let TakenDown::Down { record, keeper, .. } = taken else {
        return Err(format!("{kind:?}: {taken:?}"));
    };
    crate::kept(keeper).map_err(|reason| format!("{kind:?}: {reason}"))?;
    let control = record.map(|record| record.close_control);
    let expected = match kind {
        TakeDownKind::FromOpen | TakeDownKind::FromClosed => Some(Written::Made),
        TakeDownKind::LetGoRegistration { .. } => None,
    };
    if let Some(expected) = expected
        && control != Some(expected)
    {
        return Err(format!(
            "{kind:?}: the close's control {control:?}, not {expected:?}"
        ));
    }
    if differ != 0 {
        return Err(format!(
            "{kind:?}: {differ} words differ from the first take-down's"
        ));
    }
    Ok(())
}

/// A registration's length, a record: its future's polls and its time.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct Registration {
    polls: u32,
    micros: u32,
}

/// The receiver brought up: its station and its registration.
fn brought(cx: &mut Cx<'_>) -> Result<Result<([u8; 6], Registration), String>, Failure> {
    Ok(match cx.device(RECEIVER)?.call(BringUp, BRING_UP)? {
        BroughtUp::Up {
            station,
            phy: Some(phy),
            ..
        } => crate::phy_clean(phy.record).map(|()| {
            (
                station,
                Registration {
                    polls: phy.register_polls,
                    micros: phy.register_micros,
                },
            )
        }),
        other => Err(format!("bring-up: {other:?}")),
    })
}

/// The receiver on a fresh boot, brought up and told its sender: its
/// station and the boot's first registration.
pub(crate) fn fresh_receiver(
    cx: &mut Cx<'_>,
    sender: [u8; 6],
) -> Result<([u8; 6], Registration), Failure> {
    cx.device(RECEIVER)?.reset()?;
    let up = brought(cx)?.map_err(|reason| Failure::Fail(format!("receiver: {reason}")))?;
    match cx.device(RECEIVER)?.call(Expect { sender }, STEP)? {
        Expecting::Expecting => Ok(up),
        other @ Expecting::Refused(_) => Err(Failure::Fail(format!("receiver: expect: {other:?}"))),
    }
}

/// The receiver registered again and told its sender, then the sender's
/// frames in a window: every frame the receiver acknowledged given.
pub(crate) fn again(
    cx: &mut Cx<'_>,
    sender: [u8; 6],
) -> Result<Result<Registration, String>, Failure> {
    let registration = match brought(cx)? {
        Ok((_, registration)) => registration,
        Err(reason) => return Ok(Err(reason)),
    };
    match cx.device(RECEIVER)?.call(Expect { sender }, STEP)? {
        Expecting::Expecting => {}
        other @ Expecting::Refused(_) => return Ok(Err(format!("expect: {other:?}"))),
    }
    Ok(traffic(cx)?.map(|()| registration))
}

/// The sender's frames to the receiver in one window.
pub(crate) fn traffic(cx: &mut Cx<'_>) -> Result<Result<(), String>, Failure> {
    let posted_at = std::time::Instant::now();
    let posted = cx.device(SENDER)?.post(Burst {
        to: To::Receiver { length: LENGTH },
        frames: FRAMES,
        gap_micros: 0,
        rate: Rate::Ofdm6M,
    })?;
    let window_after = posted_at.elapsed();
    let windowed = cx.device(RECEIVER)?.call(
        Window {
            millis: WINDOW_MS,
            record: Record::Counts,
        },
        within(WINDOW_MS),
    )?;
    let frames: Bursted = cx.device(SENDER)?.wait(posted, burst_bound(FRAMES))?;
    Ok(match (&windowed, &frames) {
        (Windowed::Counted { counts, .. }, Bursted::Sent { acknowledged, .. }) => {
            went_on(counts, *acknowledged)
                .map_err(|reason| format!("{reason}; {}", told(&frames, window_after)))
        }
        (windowed, frames) => Err(format!("{windowed:?}, {frames:?}")),
    })
}

/// One take-down's sample and verdict, and the words read after it: the
/// first take-down's are the image every later one is judged against.
struct One {
    sample: serde_json::Value,
    verdict: Result<Registration, String>,
    words: Option<Vec<service::Reading>>,
}

/// One take-down of `kind`, the words after it, a registration again and
/// traffic.
fn one(
    cx: &mut Cx<'_>,
    kind: TakeDownKind,
    image: Option<&[service::Reading]>,
    sender: [u8; 6],
) -> Result<One, Failure> {
    let taken = cx.device(RECEIVER)?.call(TakeDown { kind }, BRING_UP)?;
    let (words, differs) = match taken {
        TakenDown::Down { .. } => {
            let words = snapshot(cx, RECEIVER, Snapshot::Power(PowerPoint::TakenDown))?;
            let differs = image.map(|image| differ(&words, image)).unwrap_or_default();
            (Some(words), differs)
        }
        _ => (None, Vec::new()),
    };
    let mut verdict = judged(kind, &taken, differs.len());
    let next = if matches!(taken, TakenDown::Down { .. }) {
        again(cx, sender)?
    } else {
        Err("not taken down".to_owned())
    };
    let sample = serde_json::json!({
        "kind": kind,
        "taken": taken,
        "differ": differs,
        "words": words.as_ref().map(Vec::len),
        "next": next,
    });
    if let Err(reason) = &next {
        verdict = verdict.and(Err(format!("{kind:?}: next: {reason}")));
    }
    Ok(One {
        sample,
        verdict: verdict.and(next),
        words,
    })
}

pub(crate) fn take_down(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let (receiver, first_registration) = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let first = traffic(cx)?;
    keep(cx, RECEIVER, "take-down-first-traffic", &first);
    keep(
        cx,
        RECEIVER,
        "take-down-first-registration",
        &first_registration,
    );
    let mut book = Book::new(first_registration);
    for kind in [TakeDownKind::FromOpen, TakeDownKind::FromClosed] {
        for _ in 0..RUNS {
            book.run(cx, kind, sender)?;
        }
    }
    let register = book.register_polls;
    keep(cx, RECEIVER, "take-down-register-polls", &register);
    for at in 0..MOMENTS {
        book.run(
            cx,
            TakeDownKind::LetGoRegistration {
                polls: moment(register, at),
            },
            sender,
        )?;
    }
    keep(cx, RECEIVER, "take-down", &book.samples);
    keep(cx, RECEIVER, "take-down-image", &book.image);
    // The image against the run's first cold snapshot: only the named set
    // may differ.
    match (&book.image, first_cold()) {
        (Some(image), Some(cold)) => {
            keep(
                cx,
                RECEIVER,
                "take-down-image-against-first-cold",
                &differ(image, &cold),
            );
            let outside = unexpected(image, &cold);
            if !outside.is_empty() {
                book.failed.push(format!(
                    "the image differs from the first cold outside the named set: {}",
                    outside.join(", ")
                ));
            }
        }
        _ => book
            .failed
            .push("no image or no first cold snapshot".to_owned()),
    }
    if let Err(reason) = first {
        book.failed.push(format!("the first traffic: {reason}"));
    }
    if book.failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(book.failed.join("; ")))
    }
}

/// The take-down case's samples and failures, the first take-down's words
/// (the image) and the polls of the last healthy registration, over which a
/// registration let go is swept.
struct Book {
    samples: Vec<serde_json::Value>,
    failed: Vec<String>,
    image: Option<Vec<service::Reading>>,
    register_polls: u32,
}

impl Book {
    fn new(first: Registration) -> Self {
        Self {
            samples: Vec::new(),
            failed: Vec::new(),
            image: None,
            register_polls: first.polls,
        }
    }

    /// One take-down of `kind`, kept.
    fn run(&mut self, cx: &mut Cx<'_>, kind: TakeDownKind, sender: [u8; 6]) -> Result<(), Failure> {
        let One {
            sample,
            verdict,
            words,
        } = one(cx, kind, self.image.as_deref(), sender)?;
        match verdict {
            Ok(registration) => self.register_polls = registration.polls,
            Err(reason) => self.failed.push(reason),
        }
        if self.image.is_none() {
            self.image = words;
        }
        self.samples.push(sample);
        Ok(())
    }
}

/// The run's first cold snapshot of the receiver, kept by `cold-snapshots`.
fn first_cold() -> Option<Vec<service::Reading>> {
    FIRST_COLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// A reset with the radio up as `kind` asks, the new boot followed; its
/// cold words against the run's first cold (a record) and a registration
/// again with traffic (the verdict).
fn reset_once(
    cx: &mut Cx<'_>,
    (kind, cause): (WarmResetKind, u32),
    cold: Option<&[service::Reading]>,
    sender: [u8; 6],
) -> Result<(serde_json::Value, Result<(), String>), Failure> {
    let receiver = cx.device(RECEIVER)?;
    match receiver.call(WarmReset { kind }, STEP)? {
        Resetting::Resetting => {}
        other @ Resetting::Refused(_) => {
            return Ok((
                serde_json::json!({ "kind": kind, "answer": other }),
                Err(format!("{kind:?}: {other:?}")),
            ));
        }
    }
    receiver.follow_restart()?;
    let warm = snapshot(cx, RECEIVER, Snapshot::Cold)?;
    let differs = cold.map(|cold| differ(&warm, cold));
    // The console's words come back as the ROM and the bootloader hand
    // them over (`HW_S31_CONSOLE_WORDS_AS_RECEIVED_20261129`).
    let console = crate::console_not_as_reset(&warm);
    let rf = rf_circuits_not_off(&warm);
    let read = cause_of(&warm);
    let next = again(cx, sender)?;
    let sample = serde_json::json!({
        "kind": kind,
        "cause": read,
        "differ": differs,
        "console": console,
        "rf": rf,
        "next": next,
    });
    let verdict = warm_verdict(
        kind,
        (cause, read),
        &console,
        rf.as_deref(),
        next.as_ref().map(drop).map_err(String::as_str),
    );
    Ok((sample, verdict))
}

/// What a new boot's cold snapshot reads of the RF circuits' power where it is
/// not off: the software reset keeps the word, and the bootstrap puts it at its
/// power-on value before the program runs.
fn rf_circuits_not_off(readings: &[service::Reading]) -> Option<String> {
    let read = readings
        .iter()
        .find(|reading| reading.item == Item::PmuRfPwc)
        .map(|reading| reading.value);
    (read != Some(service::Value::Word(0))).then(|| format!("PmuRfPwc {read:?}, not 0x0"))
}

/// The cause of its reset that a boot's cold snapshot reads.
fn cause_of(readings: &[service::Reading]) -> Option<u32> {
    readings.iter().find_map(|reading| match reading.value {
        service::Value::Word(cause) if reading.item == Item::ResetCause => Some(cause),
        _ => None,
    })
}

/// A warm reset's verdict: another cause than the expected one, the console's words not as received, the RF
/// circuits not off and the next bring-up's failure, each named when it is
/// there.
fn warm_verdict(
    kind: WarmResetKind,
    (cause, read): (u32, Option<u32>),
    console: &[String],
    rf: Option<&str>,
    next: Result<(), &str>,
) -> Result<(), String> {
    let mut reasons = Vec::new();
    if read != Some(cause) {
        let read = read.map_or_else(|| String::from("untold"), |read| format!("{read:#04x}"));
        reasons.push(format!("the cause {read}, not {cause:#04x}"));
    }
    if !console.is_empty() {
        reasons.push(format!("the console's words: {}", console.join(", ")));
    }
    if let Some(rf) = rf {
        reasons.push(format!("the RF circuits' power: {rf}"));
    }
    if let Err(reason) = next {
        reasons.push(format!("next: {reason}"));
    }
    if reasons.is_empty() {
        Ok(())
    } else {
        Err(format!("{kind:?}: {}", reasons.join("; ")))
    }
}

/// `warm-reset`: three software resets and two by the watchdog ([`RESETS`]) with the
/// radio up, each judged by the registration after it and its traffic.
/// What each keeps is a record: the software reset (cause 3) keeps the
/// PMU's words, the watchdog's wide one (cause 16) does not
/// (HW_S31_WARM_RESETS_PMU_20261128). The narrow one is seen to leave a start as good as the
/// others (HW_S31_NARROW_RESET_RADIO_UP_20261225). The RF circuits' power is judged: the
/// bootstrap switches them off at every start.
pub(crate) fn warm_reset(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let (receiver, first) = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    keep(cx, RECEIVER, "warm-reset-first-registration", &first);
    let cold = first_cold();
    let (mut samples, mut failed) = (Vec::new(), Vec::new());
    for reset in RESETS {
        let (sample, verdict) = reset_once(cx, reset, cold.as_deref(), sender)?;
        samples.push(sample);
        if let Err(reason) = verdict {
            failed.push(reason);
        }
    }
    keep(cx, RECEIVER, "warm-reset", &samples);
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// The radio level's task ended after a take-down, its ring's parts with
/// it: a fresh pair, traffic, a take-down from RF open, then the receiver's
/// ten restarts and the control, then a bring-up again and traffic, every
/// frame the receiver acknowledged given.
pub(crate) fn level_restart_after_take_down(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let (receiver, _) = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let mut refuted = Vec::new();
    if let Err(reason) = traffic(cx)? {
        refuted.push(format!("the first traffic: {reason}"));
    }
    let taken = cx.device(RECEIVER)?.call(
        TakeDown {
            kind: TakeDownKind::FromOpen,
        },
        BRING_UP,
    )?;
    keep(cx, RECEIVER, "level-restart-after-take-down/taken", &taken);
    if !matches!(taken, TakenDown::Down { .. }) {
        return Err(Failure::Fail(format!("receiver: take-down: {taken:?}")));
    }
    crate::level_restart::rounds(cx, RECEIVER, "after-take-down/", &mut refuted)?;
    let next = again(cx, sender)?;
    keep(cx, RECEIVER, "level-restart-after-take-down/next", &next);
    if let Err(reason) = next {
        refuted.push(format!("after the restarts: {reason}"));
    }
    if refuted.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(refuted.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_warm_reset_names_each_of_its_failures() {
        let console = vec![String::from("ConsoleKept None, not 0x1")];
        let both = warm_verdict(
            WarmResetKind::Watchdog,
            (9, Some(16)),
            &console,
            None,
            Err("no traffic"),
        );
        assert_eq!(
            both,
            Err(String::from(
                "Watchdog: the cause 0x10, not 0x09; the console's words: ConsoleKept None, not 0x1; next: no traffic"
            ))
        );
        assert_eq!(
            warm_verdict(
                WarmResetKind::Software,
                (3, Some(3)),
                &[],
                None,
                Err("no traffic")
            ),
            Err(String::from("Software: next: no traffic"))
        );
        assert!(
            warm_verdict(
                WarmResetKind::Software,
                (3, Some(3)),
                &console,
                None,
                Ok(())
            )
            .is_err()
        );
        assert_eq!(
            warm_verdict(WarmResetKind::Software, (3, Some(3)), &[], None, Ok(())),
            Ok(())
        );
        let kept = [service::Reading {
            item: Item::PmuRfPwc,
            index: 0,
            value: service::Value::Word(0xffff_0000),
        }];
        let rf = rf_circuits_not_off(&kept);
        assert!(
            warm_verdict(
                WarmResetKind::Software,
                (3, Some(3)),
                &[],
                rf.as_deref(),
                Ok(())
            )
            .is_err()
        );
        assert!(
            rf_circuits_not_off(&[]).is_some(),
            "a word that is not told"
        );
        let off = kept.map(|reading| service::Reading {
            value: service::Value::Word(0),
            ..reading
        });
        assert_eq!(rf_circuits_not_off(&off), None);
    }

    #[test]
    fn a_take_down_after_the_keeper_s_anomaly_fails() {
        let TakenDown::Down {
            record,
            cycles,
            polls,
            finished,
            ..
        } = down(Written::Made)
        else {
            panic!("down");
        };
        let after = TakenDown::Down {
            record,
            cycles,
            polls,
            finished,
            keeper: service::KeeperRecord {
                anomaly: Some(service::AnomalySeen::Length { word: 1 }),
                ..service::KeeperRecord::default()
            },
        };
        assert!(judged(TakeDownKind::FromOpen, &down(Written::Made), 0).is_ok());
        assert!(judged(TakeDownKind::FromOpen, &after, 0).is_err());
    }

    fn down(close_control: Written) -> TakenDown {
        TakenDown::Down {
            record: Some(service::TakeDownRecord { close_control }),
            cycles: 1,
            polls: 0,
            finished: true,
            keeper: service::KeeperRecord::default(),
        }
    }

    #[test]
    fn the_healthy_ends_write_the_close_s_control() {
        assert_eq!(
            judged(TakeDownKind::FromOpen, &down(Written::Made), 0),
            Ok(())
        );
        assert_eq!(
            judged(TakeDownKind::FromClosed, &down(Written::Made), 0),
            Ok(())
        );
        assert!(judged(TakeDownKind::FromOpen, &down(Written::Missed), 0).is_err());
        assert!(judged(TakeDownKind::FromClosed, &down(Written::Missed), 0).is_err());
    }

    #[test]
    fn a_let_go_registration_s_control_is_only_reported() {
        for written in [Written::Made, Written::Missed] {
            assert_eq!(
                judged(
                    TakeDownKind::LetGoRegistration { polls: 3 },
                    &down(written),
                    0
                ),
                Ok(())
            );
        }
    }

    #[test]
    fn every_kind_fails_when_a_word_differs_from_the_first_take_down_s() {
        for kind in [
            TakeDownKind::FromOpen,
            TakeDownKind::FromClosed,
            TakeDownKind::LetGoRegistration { polls: 1 },
        ] {
            assert!(judged(kind, &down(Written::Made), 1).is_err());
        }
    }

    #[test]
    fn a_take_down_not_answered_down_fails() {
        let refused = TakenDown::Refused(service::Refusal::Down);
        assert!(judged(TakeDownKind::FromOpen, &refused, 0).is_err());
    }

    fn word(item: Item, value: u32) -> service::Reading {
        service::Reading {
            item,
            index: 0,
            value: Value::Word(value),
        }
    }

    #[test]
    fn the_image_may_differ_from_the_first_cold_only_in_the_named_set() {
        let cold = [
            word(Item::PmuAnaPeriPwrCtrl, 0xc000_0000),
            word(Item::ModemSysconWifiBbCfg, 0),
            word(Item::HpSysClkrstModemCtrl0, 1),
            word(Item::ModemLpconClkConf, 4),
            word(Item::ModemSysconClkConf, 0x0020_1002),
            word(Item::PmuRfPwc, 0),
        ];
        let image = [
            word(Item::PmuAnaPeriPwrCtrl, 0),
            word(Item::ModemSysconWifiBbCfg, 0x3800),
            word(Item::HpSysClkrstModemCtrl0, 0),
            word(Item::ModemLpconClkConf, 0),
            word(Item::ModemSysconClkConf, 0x0020_0002),
            word(Item::PmuRfPwc, 0),
        ];
        assert!(unexpected(&image, &cold).is_empty());
        // Another bit of WIFI_BB_CFG, the bus clock left on, a power word.
        for outside in [
            word(Item::ModemSysconWifiBbCfg, 0x1000_3800),
            word(Item::HpSysClkrstModemCtrl0, 3),
            word(Item::ModemLpconClkConf, 6),
            word(Item::ModemSysconClkConf, 0x0020_1003),
            word(Item::PmuRfPwc, 0xffff_0000),
            word(Item::PmuAnaPeriPwrCtrl, 0x8000_0000),
        ] {
            let mut changed = image;
            if let Some(slot) = changed
                .iter_mut()
                .find(|reading| reading.item == outside.item)
            {
                *slot = outside;
            }
            assert_eq!(unexpected(&changed, &cold).len(), 1, "{outside:?}");
        }
        // An unreadable word differs.
        let mut unreadable = image;
        unreadable[1].value = Value::Unreadable;
        assert_eq!(unexpected(&unreadable, &cold).len(), 1);
    }

    #[test]
    fn the_moments_spread_over_the_operation_inside_it() {
        let moments: Vec<u32> = (0..MOMENTS).map(|at| moment(110, at)).collect();
        assert_eq!(moments, [10, 20, 30, 40, 50, 60, 70, 80, 90, 100]);
        assert!((0..MOMENTS).all(|at| moment(3, at) >= 1 && moment(3, at) < 3));
        assert!((0..MOMENTS).all(|at| moment(0, at) == 1));
    }
}

/// MEASURE: registrations of one boot, by turns behind a tuning at 20 and at 40 MHz, each with its results.
pub(crate) fn forty(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let (receiver, _) = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    for round in 0..8 {
        let taken = cx.device(RECEIVER)?.call(
            TakeDown {
                kind: TakeDownKind::FromOpen,
            },
            STEP,
        )?;
        let TakenDown::Down {
            polls: width,
            finished: true,
            ..
        } = taken
        else {
            return Err(Failure::Fail(format!("round {round}: {taken:?}")));
        };
        let stood: Vec<_> = snapshot(cx, RECEIVER, Snapshot::Power(PowerPoint::TakenDown))?
            .iter()
            .filter(|reading| reading.item == Item::ModemSysconWifiBbCfg)
            .map(|reading| format!("{:?}", reading.value))
            .collect();
        keep(cx, RECEIVER, &format!("stood/{round:02}/{width}"), &stood);
        again(cx, sender)?.map_err(Failure::Fail)?;
        let readings = snapshot(cx, RECEIVER, Snapshot::Up)?;
        let results: Vec<_> = readings
            .iter()
            .filter(|reading| {
                let name = format!("{:?}", reading.item);
                name.starts_with("Calibration") || name.starts_with("Wifi")
            })
            .map(|reading| format!("{:?}/{} {:?}", reading.item, reading.index, reading.value))
            .collect();
        keep(
            cx,
            RECEIVER,
            &format!("behind/{round:02}/{width}"),
            &results,
        );
    }
    Ok(())
}
