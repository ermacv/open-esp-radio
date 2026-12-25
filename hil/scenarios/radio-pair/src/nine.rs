//! MEASURE: the session of `tasks/752`, request 9.

use std::time::Duration;

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    Bench, BenchStep, Benched, Burst, Bursted, Rate, Record, Store, To, Turn, TurnKind, Turned,
    Window,
};
use serde_json::json;

use crate::first_frame::{fresh_receiver, fresh_sender, target};
use crate::{RECEIVER, SENDER, STEP, keep, within};

type Table = Vec<serde_json::Value>;

fn told(table: &mut Table, line: serde_json::Value) {
    println!("{line}");
    table.push(line);
}

const MAC: u32 = 0x2010_4000;
/// A bank: its enable, raw, status and clear.
#[derive(Clone, Copy)]
struct Bank {
    name: &'static str,
    enable: u32,
    raw: u32,
    status: u32,
    clear: u32,
    source: u32,
}
const FIRST: Bank = bank("mac", MAC + 0xc40, 120);
const SECOND: Bank = bank("second", MAC + 0xc2c, 120);
const POWER: Bank = bank("power", 0x2010_d8b4, 122);
const fn bank(name: &'static str, at: u32, source: u32) -> Bank {
    Bank {
        name,
        enable: at,
        raw: at + 4,
        status: at + 8,
        clear: at + 12,
        source,
    }
}

const fn word(address: u32, value: u32) -> Store {
    Store {
        address,
        value,
        byte: false,
    }
}
/// The MAC's line, 19: its word in the CLIC, pending in bit 0; its enable is the second byte.
const LINE: u32 = 0x1080_1000 + 19 * 4;
const fn line(open: bool) -> Store {
    Store {
        address: LINE + 1,
        value: open as u32,
        byte: true,
    }
}
const fn matrix(source: u32) -> (u32, u32) {
    (0x2058_52a8 + source / 32 * 4, 1 << (source % 32))
}

fn bench(cx: &mut Cx<'_>, request: Bench) -> Result<Benched, Failure> {
    match cx.device(RECEIVER)?.call(request, STEP)? {
        Benched::Refused(refusal) => Err(Failure::Fail(format!("bench: {refusal:?}"))),
        answer => Ok(answer),
    }
}

fn steps(cx: &mut Cx<'_>, steps: &[BenchStep]) -> Result<Vec<u32>, Failure> {
    match bench(cx, Bench::Steps(steps.iter().copied().collect()))? {
        Benched::Read(words) => Ok(words.to_vec()),
        other => Err(Failure::Fail(format!("steps: {other:?}"))),
    }
}

use BenchStep::{Micros, Read};
const fn put(address: u32, value: u32) -> BenchStep {
    BenchStep::Store(word(address, value))
}

fn hexed(words: &[u32]) -> Vec<String> {
    words.iter().map(|word| format!("{word:08x}")).collect()
}

/// Up, its line closed and its two banks masked and cleared.
fn up(cx: &mut Cx<'_>) -> Result<(), Failure> {
    fresh_receiver(cx, [2, 0, 0, 0, 0, 1])?;
    steps(
        cx,
        &[
            BenchStep::Store(line(false)),
            put(FIRST.enable, 0),
            put(SECOND.enable, 0),
            put(POWER.enable, 0),
            put(FIRST.clear, u32::MAX),
            put(SECOND.clear, u32::MAX),
        ],
    )?;
    Ok(())
}

/// W, S, O, A: a bit stored into RAW, seen in RAW, STATUS and the matrix; masked; cleared.
pub(crate) fn raise(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    up(cx)?;
    let bits = [0u32, 7, 12, 14, 19, 21, 27, 31];
    for bank in [FIRST, SECOND, POWER] {
        for bit in bits {
            let bit = 1u32 << bit;
            let masked = steps(
                cx,
                &[
                    put(bank.enable, 0),
                    Read(bank.raw),
                    put(bank.raw, bit),
                    Read(bank.raw),
                    Read(bank.status),
                    put(bank.enable, bit),
                    Micros(1),
                    Read(bank.enable),
                    Read(bank.status),
                ],
            )?;
            let on = steps(
                cx,
                &[
                    Read(matrix(120).0),
                    Read(matrix(124).0),
                    Read(LINE),
                    put(bank.enable, 0),
                    Micros(1),
                    Read(matrix(120).0),
                    Read(LINE),
                    put(bank.enable, bit),
                    put(bank.clear, bit),
                    Read(bank.raw),
                    Micros(100),
                    Read(bank.raw),
                ],
            )?;
            told(
                &mut table,
                json!({"bank": bank.name, "bit": format!("{bit:08x}"),
                    "before,stored raw,status masked,enable,status": hexed(&masked),
                    "matrix3,matrix3b,line,masked matrix3,line,cleared raw,later": hexed(&on)}),
            );
            steps(cx, &[put(bank.enable, 0)])?;
        }
    }
    // The MAC's own timer: its target a little ahead of the local time.
    let now = steps(
        cx,
        &[Read(0x2010_d800), Read(MAC + 0xdf0), Read(MAC + 0xdf4)],
    )?;
    let time = now.first().copied().unwrap_or(0);
    let timer = steps(
        cx,
        &[
            put(MAC + 0xdf4, time.wrapping_add(200_000)),
            put(MAC + 0xdf0, 1),
            Read(FIRST.raw),
            Micros(60_000),
            Micros(60_000),
            Micros(60_000),
            Micros(60_000),
            Read(FIRST.raw),
            Read(0x2010_d800),
            put(MAC + 0xdf0, 0),
        ],
    )?;
    told(
        &mut table,
        json!({"timer before": hexed(&now), "timer": hexed(&timer)}),
    );
    keep(cx, RECEIVER, "n-raise", &table);
    Ok(())
}

fn bit_of(bank: Bank) -> u32 {
    match bank.name {
        "mac" => 1 << 21,
        "second" => 1 << 12,
        _ => 1 << 7,
    }
}

/// F: the status, the source's place in the matrix and the line's pending bit behind the clear.
pub(crate) fn fall(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    up(cx)?;
    for bank in [FIRST, SECOND, POWER] {
        let bit = bit_of(bank);
        steps(cx, &[put(bank.enable, bit)])?;
        for (what, by, watch) in [
            ("status", word(bank.clear, bit), (bank.status, bit)),
            ("raw", word(bank.clear, bit), (bank.raw, bit)),
            ("matrix", word(bank.clear, bit), matrix(bank.source)),
            ("line", word(bank.clear, bit), (LINE, 1)),
        ] {
            let answer = bench(
                cx,
                Bench::Fall {
                    raise: word(bank.raw, bit),
                    clear: by,
                    watch,
                    trials: 1_000,
                },
            )?;
            told(
                &mut table,
                json!({"bank": bank.name, "watched": what, "answer": answer}),
            );
        }
        steps(cx, &[put(bank.enable, 0)])?;
    }
    keep(cx, RECEIVER, "n-fall", &table);
    Ok(())
}

/// C: an entry behind a closing store.
pub(crate) fn close(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    up(cx)?;
    for bank in [FIRST, SECOND] {
        let bit = bit_of(bank);
        steps(cx, &[put(bank.enable, bit), BenchStep::Store(line(true))])?;
        for (what, close, open) in [
            ("line", line(false), line(true)),
            ("enable", word(bank.enable, 0), word(bank.enable, bit)),
            ("clear", word(bank.clear, bit), word(bank.clear, bit)),
        ] {
            for delay in 0..80 {
                let answer = bench(
                    cx,
                    Bench::Close {
                        raise: word(bank.raw, bit),
                        close,
                        open,
                        clear: word(bank.clear, bit),
                        delay,
                        trials: 100,
                    },
                )?;
                told(
                    &mut table,
                    json!({"bank": bank.name, "closed by": what, "delay": delay, "answer": answer}),
                );
            }
        }
        steps(cx, &[put(bank.enable, 0), BenchStep::Store(line(false))])?;
    }
    keep(cx, RECEIVER, "n-close", &table);
    Ok(())
}

/// H: the cause left, the line closed by the entry.
pub(crate) fn stand(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    up(cx)?;
    for bank in [FIRST, SECOND] {
        let bit = bit_of(bank);
        steps(cx, &[put(bank.enable, bit), BenchStep::Store(line(true))])?;
        for _ in 0..100 {
            let answer = bench(
                cx,
                Bench::Stand {
                    raise: word(bank.raw, bit),
                    clear: word(bank.clear, bit),
                    open: line(true),
                    micros: 100,
                },
            )?;
            told(&mut table, json!({"bank": bank.name, "answer": answer}));
        }
        steps(cx, &[put(bank.enable, 0), BenchStep::Store(line(false))])?;
    }
    keep(cx, RECEIVER, "n-stand", &table);
    Ok(())
}

/// M: what `mret` does with the previous level.
pub(crate) fn level(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    up(cx)?;
    for level in [0u8, 0x1f, 0x3f, 0x5f] {
        for interrupt in [false, true] {
            let answer = bench(cx, Bench::Returned { level, interrupt })?;
            told(
                &mut table,
                json!({"level": level, "interrupt": interrupt, "answer": format!("{answer:x?}")}),
            );
        }
    }
    keep(cx, RECEIVER, "n-level", &table);
    Ok(())
}

fn frames(count: u16) -> Burst {
    Burst {
        to: To::Receiver { length: 100 },
        frames: count,
        gap_micros: 0,
        rate: Rate::Ofdm54M,
    }
}

/// R: sixty stops under the sender's frames.
pub(crate) fn around(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    for turn in 0..60 {
        let posted = cx.device(SENDER)?.post(frames(1_000))?;
        let turned = cx.device(RECEIVER)?.call(
            Turn {
                millis: 30,
                kind: TurnKind::Restart,
            },
            Duration::from_secs(10),
        )?;
        let _sent: Bursted = cx.device(SENDER)?.wait(posted, Duration::from_secs(40))?;
        if !matches!(turned, Turned::Turned { .. }) {
            return Err(Failure::Fail(format!("turn {turn}: {turned:?}")));
        }
        if turn % 10 == 0 || turn == 59 {
            let answer = bench(cx, Bench::Around)?;
            told(
                &mut table,
                json!({"turn": turn, "answer": format!("{answer:x?}")}),
            );
        }
    }
    keep(cx, RECEIVER, "n-around", &table);
    Ok(())
}

/// E: the product's handler under the sender's frames.
pub(crate) fn empty(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    bench(cx, Bench::Entries)?;
    let began = std::time::Instant::now();
    while began.elapsed() < Duration::from_secs(300) {
        let posted = cx.device(SENDER)?.post(frames(20_000))?;
        cx.device(RECEIVER)?.call(
            Window {
                millis: 4_000,
                record: Record::Counts,
            },
            within(4_000),
        )?;
        let _sent: Bursted = cx.device(SENDER)?.wait(posted, Duration::from_secs(60))?;
        let answer = bench(cx, Bench::Entries)?;
        told(&mut table, json!({"answer": answer}));
    }
    keep(cx, RECEIVER, "n-empty", &table);
    Ok(())
}

/// G: the MAC's gates closed and its reset held, a cause standing.
pub(crate) fn gates(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const GATES: u32 = 0x2010_9c14;
    const RESET: u32 = 0x2010_9c10;
    let mut table = Table::new();
    up(cx)?;
    let bit = bit_of(FIRST);
    let now = steps(cx, &[Read(GATES), Read(RESET)])?;
    let (gates, reset) = match now.as_slice() {
        [gates, reset] => (*gates, *reset),
        _ => return Err(Failure::Fail("two words".into())),
    };
    told(&mut table, json!({"gates": hexed(&now)}));
    let raised = [put(FIRST.enable, bit), put(FIRST.raw, bit), Micros(2)];
    // Held first: it leaves the block at its reset. Then the core's gate, the bus's, both.
    for (what, word, value, back) in [
        ("mac gate", GATES, gates & !(1 << 9), gates),
        ("bus gate", GATES, gates & !(1 << 10), gates),
        ("both gates", GATES, gates & !(3 << 9), gates),
        ("reset held", RESET, reset | 1 << 9, reset),
    ] {
        steps(cx, &raised)?;
        let line = steps(
            cx,
            &[
                Read(matrix(120).0),
                put(word, value),
                Micros(2),
                Read(matrix(120).0),
                put(word, back),
                Micros(2),
                Read(matrix(120).0),
                Read(FIRST.raw),
                Read(FIRST.enable),
            ],
        )?;
        told(
            &mut table,
            json!({"closed": what, "matrix up,closed,back; raw, enable": hexed(&line)}),
        );
        // The store and the read while it is closed.
        steps(cx, &raised)?;
        let access = steps(
            cx,
            &[
                Read(FIRST.enable),
                put(word, value),
                Micros(2),
                Read(FIRST.enable),
                put(FIRST.enable, 1 << 5),
                Read(FIRST.enable),
                put(word, back),
                Micros(2),
                Read(FIRST.enable),
            ],
        )?;
        told(
            &mut table,
            json!({"closed": what, "enable: before,closed,stored,back": hexed(&access)}),
        );
        steps(cx, &[put(FIRST.enable, 0), put(FIRST.clear, u32::MAX)])?;
    }
    keep(cx, RECEIVER, "n-gates", &table);
    Ok(())
}

/// The second bank's sources, a word at a time; then the MAC's words at rest, its gates closed by
/// their owner.
pub(crate) fn rest(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const GATES: u32 = 0x2010_9c14;
    let mut table = Table::new();
    up(cx)?;
    let (at, _) = matrix(120);
    let mut one = |cx: &mut Cx<'_>, what: &str, store: Option<BenchStep>| -> Result<(), Failure> {
        let mut steps_of: Vec<_> = store.into_iter().collect();
        steps_of.extend([
            Micros(2),
            Read(at),
            Read(SECOND.enable),
            Read(SECOND.raw),
            Read(SECOND.status),
            Read(FIRST.raw),
        ]);
        let words = steps(cx, &steps_of)?;
        told(
            &mut table,
            json!({"after": what, "matrix,enable,raw,status,first raw": hexed(&words)}),
        );
        Ok(())
    };
    one(cx, "up", None)?;
    one(cx, "raw 0", Some(put(SECOND.raw, 0)))?;
    one(cx, "raw 12", Some(put(SECOND.raw, 1 << 12)))?;
    one(cx, "enable 12", Some(put(SECOND.enable, 1 << 12)))?;
    one(cx, "clear 12", Some(put(SECOND.clear, 1 << 12)))?;
    one(cx, "enable 0", Some(put(SECOND.enable, 0)))?;
    one(cx, "raw 0", Some(put(SECOND.raw, 0)))?;
    one(cx, "clear all", Some(put(SECOND.clear, u32::MAX)))?;
    one(cx, "first raw 0", Some(put(FIRST.raw, 0)))?;
    one(cx, "raw 3", Some(put(SECOND.raw, 1 << 3)))?;
    one(cx, "raw 5", Some(put(SECOND.raw, 1 << 5)))?;
    let before = steps(
        cx,
        &[Read(GATES), put(FIRST.enable, 1 << 7), Read(FIRST.enable)],
    )?;
    told(&mut table, json!({"up: gates, enable": hexed(&before)}));
    crate::first_frame::stop_receiver(cx)?;
    std::thread::sleep(Duration::from_millis(100));
    let rest = steps(
        cx,
        &[
            Read(GATES),
            Read(FIRST.enable),
            put(FIRST.enable, 1 << 5),
            Read(FIRST.enable),
            Read(at),
        ],
    )?;
    told(
        &mut table,
        json!({"rest: gates, enable, stored, matrix": hexed(&rest)}),
    );
    keep(cx, RECEIVER, "n-rest", &table);
    Ok(())
}

/// C again, the cause raised by the MAC's own timer at its own moment.
pub(crate) fn timer(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    up(cx)?;
    let bit = 1 << 27;
    let bank = FIRST;
    steps(
        cx,
        &[
            put(bank.clear, bit),
            put(bank.enable, bit),
            BenchStep::Store(line(true)),
        ],
    )?;
    for (what, close, open) in [
        ("line", line(false), line(true)),
        ("enable", word(bank.enable, 0), word(bank.enable, bit)),
        ("clear", word(bank.clear, bit), word(bank.clear, bit)),
    ] {
        for delay in (0..600).step_by(3) {
            let answer = bench(
                cx,
                Bench::Close {
                    raise: word(MAC + 0xdf0, 1),
                    close,
                    open,
                    clear: word(bank.clear, bit),
                    delay,
                    trials: 200,
                },
            )?;
            told(
                &mut table,
                json!({"closed by": what, "delay": delay, "answer": answer}),
            );
        }
    }
    keep(cx, RECEIVER, "n-timer", &table);
    Ok(())
}

/// When source 121 rises, with the banks masked and as the product leaves them.
pub(crate) fn source(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    let (at, _) = matrix(121);
    for masked in [true, false] {
        if masked {
            up(cx)?;
        } else {
            fresh_receiver(cx, [2, 0, 0, 0, 0, 1])?;
        }
        let mut last = None;
        let began = std::time::Instant::now();
        while began.elapsed() < Duration::from_secs(15) {
            let words = steps(
                cx,
                &[
                    Read(at),
                    Read(FIRST.raw),
                    Read(SECOND.raw),
                    Read(SECOND.enable),
                    Read(0x2010_d8b8),
                    Read(0x2010_d8b4),
                ],
            )?;
            let up = words.first().map(|word| word & (1 << 25));
            if up != last {
                told(
                    &mut table,
                    json!({"masked": masked, "millis": began.elapsed().as_millis(), "matrix, raw, second raw, enable, power raw, enable": hexed(&words)}),
                );
                last = up;
            }
        }
        for (what, store) in [
            ("first clear", put(FIRST.clear, u32::MAX)),
            ("second clear", put(SECOND.clear, u32::MAX)),
            ("first raw 0", put(FIRST.raw, 0)),
            ("second raw 0", put(SECOND.raw, 0)),
            ("power clear", put(POWER.clear, u32::MAX)),
        ] {
            let words = steps(cx, &[store, Micros(2), Read(at)])?;
            told(
                &mut table,
                json!({"masked": masked, "after": what, "matrix": hexed(&words)}),
            );
        }
    }
    keep(cx, RECEIVER, "n-source", &table);
    Ok(())
}
