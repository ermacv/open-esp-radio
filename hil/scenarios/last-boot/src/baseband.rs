//! The 480 MHz PLL switched off under the running program and brought back, twice.
//!
//! The console runs from it, so the board leaves USB for as long, and what the program did lies in memory that a
//! reset keeps. A turn whose console does not come back is the last one: nothing is switched off again, the
//! program's watchdog is awaited, and the next start tells the record. A board that stays silent has its
//! port switched off and on, which takes the record.

use std::time::{Duration, Instant};

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_last_boot::{
    ANALOG, ANALOG_FLAGS, AskBaseband, AskConsole, AskGates, AskSeen, BasebandRecord, CALIBRATED,
    CALIBRATION_STOPPED, Found, GATE_480M, LOCKED, LeaveBasebandOff, POWER, POWER_I2C,
    REFERENCE_160M, Reached, ReadBaseband, Stands, TurnBaseband, Way,
};
use oer_protocols_hil_protocol::GetBootStatus;

/// The bound of an answer, and of the console's leave behind one.
const ANSWER: Duration = Duration::from_secs(5);
/// From the console's loss on the program's watchdog is given so long before the next start is sought: the PLL is
/// off for three seconds, the program waits twelve to be heard, and the watchdog holds nine. The search for the
/// lost console took ten of them at the least.
const WATCHDOG: Duration = Duration::from_secs(20);
/// The bound of a turn's end behind its console's return: the program waits twelve seconds to be heard.
const HEARD: Duration = Duration::from_secs(20);
/// How often the PLL goes off.
const TURNS: usize = 2;

/// The PLL goes off and comes back with every word that it had, the calibration's own flags apart and the one that a
/// radio writes, which comes back as the chip's own ([`CHARGE_PUMP`]); the console
/// returns on the same boot, and the second turn is as the first.
pub fn goes_off_and_comes_back(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let gates = cx.call(AskGates, ANSWER)?;
    let mut differ = Vec::new();
    for turn in 1..=TURNS {
        cx.call(TurnBaseband, ANSWER)?;
        let left = cx.leaves_its_boot(ANSWER)?;
        if let Err(lost) = cx.console_returned() {
            return Err(told_by_the_next_start(cx, turn, &lost));
        }
        let record = cx.call(AskBaseband, ANSWER)?;
        cx.measure(
            format!("turn-{turn}"),
            serde_json::json!({ "left_after_ms": left.as_millis(), "record": record }),
        );
        let now = cx.call(AskGates, ANSWER)?;
        // The crypto clocks' end shut their reference, which its next user opens.
        let wanted = oer_hil_services_last_boot::Gates {
            reference_240m: Stands::Shut,
            ..gates
        };
        if now != wanted {
            differ.push(format!("turn {turn}: the gates read {now:?}"));
        }
        differ.extend(
            wrong(&record)
                .into_iter()
                .map(|why| format!("turn {turn}: {why}")),
        );
        // A PLL that is not what it was is not switched off again.
        if !differ.is_empty() {
            return Err(Failure::Fail(differ.join("; ")));
        }
        is_over(cx)?;
    }
    Ok(())
}

/// Wait for the end of a turn, and be heard until it: the program waits for a request behind each, and takes the
/// next turn only behind that. One asked for before has its console off all the while.
///
/// SOURCE: HW_S31_BBPLL_OFF_AND_BACK_20270101, its second run.
fn is_over(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let began = Instant::now();
    loop {
        let record = cx.call(AskBaseband, ANSWER)?;
        if record.reached == Some(Reached::Heard) {
            return Ok(());
        }
        if began.elapsed() > HEARD {
            return Err(Failure::Fail(format!(
                "the turn is not over: it reached {:?}",
                record.reached
            )));
        }
    }
}

/// The PLL's words as the program before left them, and behind a cut of the power, which takes what any
/// program wrote into the analog block: the chip's own. Nothing is switched.
pub fn has_words_of_the_chip_s_own(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let read = |cx: &mut Cx<'_>, when: &str| {
        cx.call(ReadBaseband, ANSWER)?;
        let record = cx.call(AskBaseband, ANSWER)?;
        cx.measure(
            when,
            serde_json::to_value(record.before).unwrap_or_default(),
        );
        record
            .before
            .analog
            .ok_or_else(|| Failure::Fail(format!("{when}: the analog block was not read")))
    };
    let _found = read(cx, "as-found")?;
    cx.power_cycle()?;
    let own = read(cx, "behind-a-cut")?;
    match byte(own, CHARGE_PUMP) {
        Some(CHARGE_PUMP_S_OWN) => Ok(()),
        other => Err(Failure::Fail(format!(
            "behind a cut the register {CHARGE_PUMP:#x} reads {other:x?}, not {CHARGE_PUMP_S_OWN:#04x}"
        ))),
    }
}

/// How a start comes about, the reset cause that hart 0 reads behind it, and whether the console stays through it, so that
/// every line of that start is heard.
const STARTS: [(&str, Comes, u8, Lines); 4] = [
    (
        "behind-a-cut",
        Comes::Cut,
        crate::POWER_ON,
        Lines::MayBeLost,
    ),
    (
        "behind-the-software-s-reset",
        Comes::Of(Way::Restart),
        crate::SOFTWARE,
        Lines::Heard,
    ),
    (
        "behind-the-watchdog-s-narrow-reset",
        Comes::Of(Way::Starved),
        crate::WATCHDOG_OF_THE_SYSTEM,
        Lines::Heard,
    ),
    (
        "behind-the-watchdog-s-whole-reset",
        Comes::Of(Way::Starved),
        crate::WATCHDOG_OF_ALL,
        Lines::MayBeLost,
    ),
];

#[derive(Clone, Copy)]
enum Comes {
    Cut,
    Of(Way),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Lines {
    Heard,
    MayBeLost,
}

/// What a start says of the flash's timing that its sweep chose.
///
/// SOURCE: `soc/espressif/family/platform/bootstrap/src/runtime.rs`.
const TUNED: &str = "flash timing {}, direct reads {} cached reads {}";

/// Every start brings the PLL on and awaits its calibration, whatever reset came before: behind each the switches read so, the
/// console is as its bootstrap left it, and the flash was tuned on a clock of that PLL. That its program runs at all says
/// the same: it was copied out of the flash at the tuned clock, and its checksum held.
pub fn is_on_behind_every_start(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut differ = Vec::new();
    for (name, comes, cause, lines) in STARTS {
        let before = cx.heard()?.len();
        match comes {
            Comes::Cut => {
                cx.power_cycle()?;
            }
            Comes::Of(way) => {
                crate::end(cx, way)?;
            }
        }
        let told = cx.call(GetBootStatus, ANSWER)?;
        cx.call(ReadBaseband, ANSWER)?;
        let words = cx.call(AskBaseband, ANSWER)?.before;
        let console = cx.call(AskConsole, ANSWER)?;
        let tuned = crate::console::said_since(cx, before)?
            .find(|said| said.format == TUNED)
            .map(|said| format!("{:?}", said.values));
        cx.measure(
            name,
            serde_json::json!({
                "cause": told.raw_reset_reason,
                "words": words,
                "console": console,
                "flash": tuned,
            }),
        );
        differ.extend(
            unlike_a_start(
                (told.raw_reset_reason, cause),
                words.switches,
                console.found,
                (tuned.is_some(), lines),
            )
            .into_iter()
            .map(|why| format!("{name}: {why}")),
        );
    }
    if differ.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(differ.join("; ")))
    }
}

/// MEASURE: one start that finds the PLL off. The watchdog's narrow reset ends a program that took the PLL down. Where the board
/// stays silent for forty seconds its port goes off and on. Everything is measured before it is judged.
pub fn is_found_off(cx: &mut Cx<'_>) -> Result<(), Failure> {
    // The watchdog's reset is narrow as the first failure of a row, which a cut of the power begins.
    cx.power_cycle()?;
    let usual = cx.call(AskSeen, ANSWER)?;
    cx.measure(
        "a-usual-start",
        serde_json::to_value(usual).unwrap_or_default(),
    );
    let before = cx.heard()?.len();
    cx.call(LeaveBasebandOff, ANSWER)?;
    cx.leaves_its_boot(ANSWER)?;
    let lost = Instant::now();
    // The watchdog's hold, and then the board is sought until forty seconds are over.
    let mut silent = None;
    while let Err(why) = cx
        .follow_restart_unread(Duration::from_secs(5))
        .map(|_boot| ())
    {
        if lost.elapsed() > SILENT {
            silent = Some(why);
            break;
        }
    }
    let back = lost.elapsed();
    if let Some(why) = silent {
        let cut = match cx.power_cycle() {
            Ok(_) => "the board answers behind a cut of its power".into(),
            Err(dark) => format!("nor behind a cut of its power: {dark:?}"),
        };
        return Err(Failure::Fail(format!(
            "silent for {back:?}: {why:?}; {cut}"
        )));
    }
    let told = cx.call(GetBootStatus, ANSWER)?;
    let seen = cx.call(AskSeen, ANSWER)?;
    let turn = cx.call(AskBaseband, ANSWER)?;
    let console = cx.call(AskConsole, ANSWER)?;
    cx.call(ReadBaseband, ANSWER)?;
    let words = cx.call(AskBaseband, ANSWER)?.before;
    let lines: Vec<String> = crate::console::said_since(cx, before)?
        .map(|said| said.format.clone())
        .collect();
    cx.measure(
        "a-start-that-finds-it-off",
        serde_json::json!({
            "back_after_ms": back.as_millis(),
            "cause": told.raw_reset_reason,
            "end": format!("{:?}", told.end),
            "seen": seen,
            "turn": turn,
            "console": console,
            "words": words,
            "lines": lines,
        }),
    );
    let mut differ = Vec::new();
    if told.raw_reset_reason != crate::WATCHDOG_OF_THE_SYSTEM {
        differ.push(format!("the cause is {:#04x}", told.raw_reset_reason));
    }
    if turn.reached != Some(Reached::Off) || turn.off & ON != 0 {
        differ.push(format!(
            "the program left it {:?}, {:#04x}",
            turn.reached, turn.off
        ));
    }
    match seen.pll {
        Some(pll) if pll as u8 & CALIBRATED == 0 => {}
        other => differ.push(format!("the start found the PLL {other:x?}")),
    }
    if seen.flash.map(|flash| flash as u8) != Some(3) {
        differ.push(format!("the flash's timing is {:x?}", seen.flash));
    }
    if words.switches != ALL_ON {
        differ.push(format!("the switches read {:#04x}", words.switches));
    }
    if words.analog.and_then(|values| byte(values, CHARGE_PUMP)) != Some(CHARGE_PUMP_S_OWN) {
        differ.push(format!("the analog block reads {:x?}", words.analog));
    }
    if differ.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(differ.join("; ")))
    }
}

/// How long a board may stay silent before its port is cut.
const SILENT: Duration = Duration::from_secs(40);

/// What of a start is not as it should be: its cause, read and expected; the PLL's switches; its console; and the
/// line of the flash's timing, heard or not, and whether it had to be.
fn unlike_a_start(
    (read, cause): (u8, u8),
    switches: u8,
    console: Found,
    (tuned, lines): (bool, Lines),
) -> Vec<String> {
    let mut unlike = Vec::new();
    if read != cause {
        unlike.push(format!("the cause is {read:#04x}, not {cause:#04x}"));
    }
    if switches != ALL_ON {
        unlike.push(format!("the switches read {switches:#04x}"));
    }
    if console != Found::AsWanted {
        unlike.push(format!("the console was {console:?}"));
    }
    if !tuned && lines == Lines::Heard {
        unlike.push("no line told of the flash's timing".into());
    }
    unlike
}

/// What `values` have of the analog register `register`.
fn byte(values: [u8; ANALOG.len()], register: u8) -> Option<u8> {
    let mut registers = ANALOG.into_iter().zip(values);
    registers.find_map(|(at, value)| (at == register).then_some(value))
}

/// The analog register of the charge pump's discharge and the reference's divider, which a radio's PHY writes
/// 0x70, and what the chip has there by itself.
///
/// SOURCE: HW_S31_BBPLL_OWN_WORDS_20270101.
const CHARGE_PUMP: u8 = 2;
const CHARGE_PUMP_S_OWN: u8 = 0x50;

/// The console did not come back in `turn`: the record by the start that the watchdog makes, or none
/// behind a cut of the board's power.
fn told_by_the_next_start(cx: &mut Cx<'_>, turn: usize, lost: &Failure) -> Failure {
    let told = match cx.follow_restart_unread(WATCHDOG).map(|_boot| ()) {
        Ok(()) => match cx.call(AskBaseband, ANSWER) {
            Ok(record) => {
                cx.measure(
                    format!("turn-{turn}-by-the-next-start"),
                    serde_json::to_value(record).unwrap_or_default(),
                );
                format!("the next start tells {record:?}")
            }
            Err(silent) => format!("the next start tells no record: {silent:?}"),
        },
        Err(silent) => {
            let cut = match cx.power_cycle() {
                Ok(_) => "the board answers behind a cut of its power".into(),
                Err(dark) => format!("nor behind a cut of its power: {dark:?}"),
            };
            format!("no start answers: {silent:?}; {cut}")
        }
    };
    Failure::Fail(format!(
        "turn {turn}: the console did not come back: {lost:?}; {told}"
    ))
}

/// The PLL on with its reference, and its calibration ended and stopped.
const ON: u8 = GATE_480M | POWER | POWER_I2C | REFERENCE_160M;
const CALIBRATION: u8 = CALIBRATED | CALIBRATION_STOPPED;
const ALL_ON: u8 = ON | CALIBRATION;

/// What of a turn's `record` is not as it should be.
fn wrong(record: &BasebandRecord) -> Vec<String> {
    let mut wrong = Vec::new();
    if !matches!(record.reached, Some(Reached::Back | Reached::Heard)) {
        wrong.push(format!("the turn reached {:?}", record.reached));
    }
    for (when, switches, wanted, of) in [
        ("before", record.before.switches, ON, ON),
        ("off", record.off, 0, ON),
        ("back", record.back.switches, ALL_ON, ALL_ON),
    ] {
        if switches & of != wanted {
            wrong.push(format!("{when}: the switches read {switches:#04x}"));
        }
    }
    match (record.before.analog, record.back.analog) {
        (Some(before), Some(back)) => {
            // Behind a shut bus every register reads zero.
            if before.iter().all(|value| *value == 0) {
                wrong.push("before: the analog block reads zero".into());
            }
            for ((register, before), back) in ANALOG.into_iter().zip(before).zip(back) {
                let as_wanted = match register {
                    ANALOG_FLAGS => before & LOCKED == back & LOCKED,
                    // The off takes what a radio wrote there.
                    CHARGE_PUMP => back == CHARGE_PUMP_S_OWN,
                    _ => before == back,
                };
                if !as_wanted {
                    wrong.push(format!(
                        "the analog register {register:#x} was {before:#04x} and is {back:#04x}"
                    ));
                }
            }
        }
        (before, back) => wrong.push(format!("the analog block: {before:?}, then {back:?}")),
    }
    wrong
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_hil_services_last_boot::Baseband;

    const ANALOG_BEFORE: [u8; ANALOG.len()] =
        [0x18, 0x25, 0x70, 8, 0x63, 0x80, 0x63, 0xc2, 0x96, 3];
    const ANALOG_BACK: [u8; ANALOG.len()] = [0x18, 0x25, 0x50, 8, 0x63, 0x80, 0x63, 0xc2, 0x96, 3];

    const GOOD: BasebandRecord = BasebandRecord {
        reached: Some(Reached::Back),
        before: Baseband {
            switches: GATE_480M | POWER | POWER_I2C | REFERENCE_160M,
            analog: Some(ANALOG_BEFORE),
        },
        off: CALIBRATED,
        back: Baseband {
            switches: 0x3f,
            analog: Some(ANALOG_BACK),
        },
        calibrated_us: 20,
    };

    fn back(at: usize, value: u8) -> BasebandRecord {
        let mut analog = ANALOG_BACK;
        analog[at] = value;
        BasebandRecord {
            back: Baseband {
                analog: Some(analog),
                ..GOOD.back
            },
            ..GOOD
        }
    }

    /// The hardware's flags may differ, but for the lock.
    #[test]
    fn a_turn_with_every_word_back_is_good() {
        assert!(wrong(&GOOD).is_empty());
        assert!(wrong(&back(7, 0x80)).is_empty());
        assert_eq!(wrong(&back(7, 0x40)).len(), 1);
    }

    #[test]
    fn a_start_with_its_pll_its_console_and_its_flash_is_good_and_each_lack_is_told() {
        let of = |read, switches, console, tuned, lines| {
            unlike_a_start((read, 3), switches, console, (tuned, lines)).len()
        };
        let good = Found::AsWanted;
        assert_eq!(of(3, 0x3f, good, true, Lines::Heard), 0);
        assert_eq!(of(3, 0x3f, good, false, Lines::MayBeLost), 0);
        assert_eq!(of(3, 0x3f, good, false, Lines::Heard), 1);
        assert_eq!(of(3, 0x1f, good, true, Lines::Heard), 1);
        assert_eq!(of(3, 0x3f, Found::SetUp, true, Lines::Heard), 1);
        assert_eq!(of(9, 0x3f, good, true, Lines::Heard), 1);
    }

    #[test]
    fn a_register_a_switch_or_a_step_that_is_not_the_wanted_one_is_told() {
        assert_eq!(wrong(&back(5, 0)).len(), 1);
        // What a radio wrote is not the chip's own.
        assert_eq!(wrong(&back(2, 0x70)).len(), 1);
        for bad in [
            BasebandRecord { off: POWER, ..GOOD },
            BasebandRecord {
                reached: Some(Reached::On),
                ..GOOD
            },
            BasebandRecord {
                back: Baseband {
                    switches: 0x1f,
                    ..GOOD.back
                },
                ..GOOD
            },
            BasebandRecord {
                back: Baseband {
                    analog: None,
                    ..GOOD.back
                },
                ..GOOD
            },
        ] {
            assert_eq!(wrong(&bad).len(), 1, "{bad:?}");
        }
        let unread = Baseband {
            analog: Some([0; ANALOG.len()]),
            ..GOOD.before
        };
        assert!(
            wrong(&BasebandRecord {
                before: unread,
                ..GOOD
            })
            .contains(&"before: the analog block reads zero".to_owned())
        );
    }
}
