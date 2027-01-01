//! The 480 MHz PLL switched off under the running program and brought back, twice.
//!
//! The console runs from it, so the board leaves USB for as long, and what the program did lies in memory that a
//! reset keeps. A turn whose console does not come back is the last one: nothing is switched off again, the
//! program's watchdog is awaited, and the next start tells the record. A board that stays silent has its
//! port switched off and on, which takes the record.

use std::time::{Duration, Instant};

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_last_boot::{
    ANALOG, ANALOG_FLAGS, AskBaseband, AskGates, BasebandRecord, CALIBRATED, CALIBRATION_STOPPED,
    GATE_480M, LOCKED, POWER, POWER_I2C, REFERENCE_160M, Reached, ReadBaseband, Stands,
    TurnBaseband,
};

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

/// What of a turn's `record` is not as it should be.
fn wrong(record: &BasebandRecord) -> Vec<String> {
    const ON: u8 = GATE_480M | POWER | POWER_I2C | REFERENCE_160M;
    const CALIBRATION: u8 = CALIBRATED | CALIBRATION_STOPPED;
    let mut wrong = Vec::new();
    if !matches!(record.reached, Some(Reached::Back | Reached::Heard)) {
        wrong.push(format!("the turn reached {:?}", record.reached));
    }
    for (when, switches, wanted, of) in [
        ("before", record.before.switches, ON, ON),
        ("off", record.off, 0, ON),
        (
            "back",
            record.back.switches,
            ON | CALIBRATION,
            ON | CALIBRATION,
        ),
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
