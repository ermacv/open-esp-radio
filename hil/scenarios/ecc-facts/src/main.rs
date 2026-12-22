//! The ECC accelerator's facts on the stand (`tasks/718`), over the probe
//! `esp32s31-ecc-facts`. Every number the image answers is a measure of the
//! results file.
//!
//! A case fails when a result differs from the host's own curve or AES, when
//! a calculation does not end, when the clock word's reset does not
//! leave the accelerator able to calculate, and when an interrupt does not come once. The
//! borders pass when answered: their table is the result.
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

mod reference;

use std::time::Duration;

use oer_hil_services_ecc_facts::{
    By, CLOCKED, Calculate, Calculated, Chain, Chained, Clocks, Compute, Computed, Cut, Encrypt,
    Encrypted, End, Find, Found, Interrupted, Next, Number, Operands, Request, SoftwareWork,
    Source, Start, Then, Work,
};
use oer_protocols_hil_protocol::Service as _;
use oer_tools_hil_harness::{Case, Cx, Failure, Scenario, check};
use reference::{Draw, ONE, ORDER, PRIME, ZERO, minus_one, plus_one};
use serde_json::{Value, json};

const SCENARIO: Scenario = Scenario::new("ecc-facts", "esp32s31-ecc-facts", &[Request::KEYS]);

const CASES: [Case; 8] = [
    Case {
        name: "words-before-the-first-write",
        run: words_before_the_first_write,
    },
    Case {
        name: "times",
        run: times,
    },
    Case {
        name: "borders",
        run: borders,
    },
    Case {
        name: "software",
        run: software,
    },
    Case {
        name: "root-by-multiplications",
        run: root_by_multiplications,
    },
    Case {
        name: "cut-in-the-middle",
        run: cut_in_the_middle,
    },
    Case {
        name: "interrupt",
        run: interrupt,
    },
    Case {
        name: "aes",
        run: aes,
    },
];

/// Runs of each cell of the times.
const RUNS: u16 = 256;
/// Runs of a cell that takes a chain of calculations.
const CHAINS: u16 = 16;
/// One command's answer: a calculation is given up after 100 ms, a chain's
/// each.
const ANSWER: Duration = Duration::from_secs(5);

const SOURCES: [(Source, &str); 2] = [
    (Source::Crystal, "crystal"),
    (Source::Reference240, "reference-240"),
];

const WORKS: [(Work, &str); 6] = [
    (Work::Multiply, "multiply"),
    (Work::MultiplyConstantTime, "multiply-constant-time"),
    (Work::Check, "check"),
    (Work::Add, "add"),
    (Work::ModMultiply, "mod-multiply"),
    (Work::ModDivide, "mod-divide"),
];

fn main() -> oer_tools_hil_harness::Main {
    oer_tools_hil_harness::main(&SCENARIO, &[oer_tools_hil_harness::Group::any(&CASES)])
}

/// The least, the greatest and the mean of a cell's cycles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Spread {
    count: u32,
    least: u32,
    most: u32,
    sum: u64,
}

impl Spread {
    const EMPTY: Self = Self {
        count: 0,
        least: u32::MAX,
        most: 0,
        sum: 0,
    };

    fn add(&mut self, cycles: u32) {
        self.count = self.count.saturating_add(1);
        self.least = self.least.min(cycles);
        self.most = self.most.max(cycles);
        self.sum = self.sum.saturating_add(u64::from(cycles));
    }

    fn value(self) -> Value {
        json!({
            "count": self.count,
            "least": self.least,
            "most": self.most,
            "mean": self.sum.checked_div(u64::from(self.count)),
        })
    }
}

/// The words as names, so that the results file is read without this source.
fn clocks(clocks: &Clocks) -> Value {
    let named = |set: [bool; 6]| -> Vec<&str> {
        CLOCKED
            .into_iter()
            .zip(set)
            .filter_map(|(name, set)| set.then_some(name))
            .collect()
    };
    let [memory_off, memory_forced] = clocks.memory_off_and_forced;
    json!({
        "open": named(clocks.open),
        "in-reset": named(clocks.reset),
        "source": clocks.source,
        "dpa-level": clocks.level.level,
        "dpa-level-selected": clocks.level.selected,
        "reference-240-open": clocks.reference.open,
        "reference-240-divider": clocks.reference.divider,
        "memory-mode": clocks.memory_mode,
        "memory-off": memory_off,
        "memory-forced": memory_forced,
    })
}

fn find(cx: &mut Cx<'_>, name: &str) -> Result<Found, Failure> {
    let found = cx.call(Find, ANSWER)?;
    let boot = format!("{:?}", cx.boot()?);
    cx.measure(
        name,
        json!({
            "boot": boot,
            "before": clocks(&found.before),
            "now": clocks(&found.now),
            "fused-constant-time": found.fused_constant_time,
            "fused-dpa-level": found.fused_level,
            "cycles-a-micro": found.cycles_a_micro,
        }),
    );
    Ok(found)
}

/// As the run found the board, and once more after a reset of the chip.
fn words_before_the_first_write(cx: &mut Cx<'_>) -> Result<(), Failure> {
    find(cx, "words/at-the-start")?;
    cx.reset()?;
    find(cx, "words/after-a-reset")?;
    Ok(())
}

fn calculate(
    cx: &mut Cx<'_>,
    source: Source,
    work: Work,
    operands: Operands,
) -> Result<End, Failure> {
    match cx.call(
        Calculate {
            source,
            work,
            operands,
        },
        ANSWER,
    )? {
        Calculated::Ended(end) => Ok(end),
        Calculated::Late => Err(Failure::Fail(format!(
            "{work:?} from {source:?} did not end: {operands:?}"
        ))),
    }
}

/// Operands of `work` drawn at random, and what it answers by the host's
/// curve.
fn drawn(draw: &mut Draw, work: Work) -> (Operands, Expected) {
    let point = draw.point();
    let (x, y) = point.words();
    match work {
        Work::Multiply | Work::MultiplyConstantTime => {
            let k = draw.scalar();
            let expected = point.times(&k).words();
            (
                Operands {
                    k,
                    px: x,
                    py: y,
                    ..Operands::default()
                },
                Expected::Point(expected),
            )
        }
        Work::Check => (
            Operands {
                px: x,
                py: y,
                ..Operands::default()
            },
            Expected::OnCurve,
        ),
        Work::Add => {
            let other = draw.point();
            let (qx, qy) = other.words();
            (
                Operands {
                    px: x,
                    py: y,
                    qx,
                    qy,
                    qz: ONE,
                    ..Operands::default()
                },
                Expected::Point(point.plus(&other).words()),
            )
        }
        Work::ModMultiply | Work::ModDivide => (
            Operands {
                px: x,
                py: y,
                ..Operands::default()
            },
            Expected::Py(if work == Work::ModMultiply {
                reference::product(&x, &y)
            } else {
                reference::quotient(&x, &y)
            }),
        ),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Expected {
    Point((Number, Number)),
    OnCurve,
    Py(Number),
}

impl Expected {
    fn met(self, end: &End) -> bool {
        match self {
            Self::Point(point) => (end.memories.px, end.memories.py) == point,
            Self::OnCurve => end.on_curve,
            Self::Py(number) => end.memories.py == number,
        }
    }
}

/// Each calculation from each source, its operands random: its time, and its
/// result the host's.
fn times(cx: &mut Cx<'_>) -> Result<(), Failure> {
    find(cx, "times/words")?;
    let mut draw = Draw::new();
    for (source, source_name) in SOURCES {
        for (work, work_name) in WORKS {
            let mut spread = Spread::EMPTY;
            for _ in 0..RUNS {
                let (operands, expected) = drawn(&mut draw, work);
                let end = calculate(cx, source, work, operands)?;
                check(
                    expected.met(&end),
                    format!(
                        "{source_name}/{work_name}: {operands:?} gave {end:?}, not {expected:?}"
                    ),
                )?;
                spread.add(end.cycles);
            }
            cx.measure(format!("times/{source_name}/{work_name}"), spread.value());
        }
    }
    Ok(())
}

/// What each calculation answers where the contract stops.
fn borders(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    let point = draw.point();
    let (px, py) = point.words();
    let (_, opposite) = point.negated().words();
    let at = Operands {
        px,
        py,
        ..Operands::default()
    };
    let added = |qx, qy, qz| Operands { qx, qy, qz, ..at };
    let scalar = |k| Operands { k, ..at };
    let cells = [
        ("scalar-0", Work::MultiplyConstantTime, scalar(ZERO)),
        ("scalar-1", Work::MultiplyConstantTime, scalar(ONE)),
        (
            "scalar-n-less-1",
            Work::MultiplyConstantTime,
            scalar(minus_one(&ORDER)),
        ),
        ("scalar-n", Work::MultiplyConstantTime, scalar(ORDER)),
        (
            "scalar-n-and-1",
            Work::MultiplyConstantTime,
            scalar(plus_one(&ORDER)),
        ),
        ("scalar-0-plain", Work::Multiply, scalar(ZERO)),
        ("scalar-n-plain", Work::Multiply, scalar(ORDER)),
        ("add-equal", Work::Add, added(px, py, ONE)),
        ("add-opposite", Work::Add, added(px, opposite, ONE)),
        ("add-infinity", Work::Add, added(ONE, ONE, ZERO)),
        (
            "check-off-curve",
            Work::Check,
            Operands {
                py: plus_one(&py),
                ..at
            },
        ),
        ("check-0-0", Work::Check, Operands::default()),
        ("check-x-p", Work::Check, Operands { px: PRIME, ..at }),
        (
            "multiply-off-curve",
            Work::MultiplyConstantTime,
            Operands {
                k: draw.scalar(),
                py: plus_one(&py),
                ..at
            },
        ),
        ("divide-0-by-0", Work::ModDivide, Operands::default()),
        (
            "divide-1-by-0",
            Work::ModDivide,
            Operands {
                px: ONE,
                ..Operands::default()
            },
        ),
        (
            "divide-1-by-1",
            Work::ModDivide,
            Operands {
                px: ONE,
                py: ONE,
                ..Operands::default()
            },
        ),
        (
            "multiply-0",
            Work::ModMultiply,
            Operands {
                px,
                ..Operands::default()
            },
        ),
        (
            "multiply-p",
            Work::ModMultiply,
            Operands {
                px,
                py: PRIME,
                ..Operands::default()
            },
        ),
    ];
    let known = [
        ("scalar-1", (px, py)),
        ("scalar-n-less-1", (px, opposite)),
        ("add-equal", point.plus(&point).words()),
    ];
    for (name, work, operands) in cells {
        let end = calculate(cx, Source::Reference240, work, operands)?;
        let expected = known
            .iter()
            .find_map(|(of, point)| (*of == name).then_some(*point));
        let memories = end.memories;
        cx.measure(
            format!("borders/{name}"),
            json!({
                "cycles": end.cycles,
                "on-curve": end.on_curve,
                "px": hex(&memories.px),
                "py": hex(&memories.py),
                "qx": hex(&memories.qx),
                "qy": hex(&memories.qy),
                "qz": hex(&memories.qz),
                "as-the-curve": expected.map(|point| (memories.px, memories.py) == point),
            }),
        );
    }
    Ok(())
}

/// A number as its digits, the most significant first.
fn hex(number: &Number) -> String {
    number
        .iter()
        .rev()
        .map(|word| format!("{word:08x}"))
        .collect()
}

/// A point as the image's software answers it: x and the parity of y.
fn parity((x, y): (Number, Number)) -> (Number, Number) {
    let [low, ..] = y;
    (x, [low & 1, 0, 0, 0, 0, 0, 0, 0])
}

/// The software curve on the same hart, and its results the host's.
fn software(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    for (work, name, runs) in [
        (SoftwareWork::Multiply, "multiply", RUNS),
        (SoftwareWork::Double, "double", RUNS),
        (SoftwareWork::Root, "root", RUNS),
        (SoftwareWork::Inverse, "inverse", RUNS),
    ] {
        let mut spread = Spread::EMPTY;
        for _ in 0..runs {
            let k = draw.scalar();
            let point = draw.point();
            let (px, py) = point.words();
            let expected = match work {
                SoftwareWork::Multiply => parity(point.times(&k).words()),
                SoftwareWork::Double => parity(point.plus(&point).words()),
                SoftwareWork::Root => (reference::root(&px), ZERO),
                SoftwareWork::Inverse => (reference::quotient(&ONE, &px), ZERO),
            };
            match cx.call(Compute { work, k, px, py }, ANSWER)? {
                Computed::Ended { cycles, x, y } if (x, y) == expected => spread.add(cycles),
                other => {
                    return Err(Failure::Fail(format!(
                        "software {name}: {other:?}, not {expected:?}"
                    )));
                }
            }
        }
        cx.measure(format!("software/{name}"), spread.value());
    }
    Ok(())
}

/// The root by the accelerator's own multiplications, and the inverse by one
/// division.
fn root_by_multiplications(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    for (source, name) in SOURCES {
        let mut spread = Spread::EMPTY;
        let mut inverse = Spread::EMPTY;
        let mut count = 0;
        for _ in 0..CHAINS {
            let base = draw.point().words().0;
            match cx.call(Chain { source, base }, ANSWER)? {
                Chained::Ended {
                    cycles,
                    multiplications,
                    root,
                } if root == reference::root(&base) => {
                    spread.add(cycles);
                    count = multiplications;
                }
                other => return Err(Failure::Fail(format!("root of {base:?}: {other:?}"))),
            }
            let end = calculate(
                cx,
                source,
                Work::ModDivide,
                Operands {
                    px: ONE,
                    py: base,
                    ..Operands::default()
                },
            )?;
            check(
                end.memories.py == reference::quotient(&ONE, &base),
                format!("inverse of {base:?}: {end:?}"),
            )?;
            inverse.add(end.cycles);
        }
        cx.measure(
            format!("root/{name}"),
            json!({ "multiplications": count, "cycles": spread.value() }),
        );
        cx.measure(format!("inverse/{name}"), inverse.value());
    }
    Ok(())
}

/// The places of a cut, in microseconds from the start.
const CUTS: [u16; 10] = [0, 1, 5, 20, 50, 100, 200, 500, 1_000, 2_000];

/// A constant-time multiplication cut at several places by each reset, and
/// by nothing: when its start clears, and a known one started right after
/// the cut.
fn cut_in_the_middle(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    let work = Work::MultiplyConstantTime;
    let mut wrong = 0_u32;
    for (by, name) in [
        (By::Nothing, "nothing"),
        (By::OwnReset, "own-reset"),
        (By::ClockReset, "clock-reset"),
    ] {
        let mut rows = Vec::new();
        for micros in CUTS {
            let (operands, _) = drawn(&mut draw, work);
            let (known, expected) = drawn(&mut draw, work);
            let mut cut = |then| {
                cx.call(
                    Cut {
                        calculate: Calculate {
                            source: Source::Reference240,
                            work,
                            operands,
                        },
                        micros,
                        by,
                        then,
                    },
                    ANSWER,
                )
            };
            let waited = cut(Then::Wait)?;
            let followed = cut(Then::Multiply {
                k: known.k,
                px: known.px,
                py: known.py,
            })?;
            let (right, next_cycles) = match followed.next {
                Next::Product { cycles, x, y } => {
                    (expected == Expected::Point((x, y)), Some(cycles))
                }
                Next::Cleared(_) | Next::Late => (false, None),
            };
            if by == By::ClockReset && !right {
                wrong = wrong.saturating_add(1);
            }
            rows.push(json!({
                "micros": micros,
                "too-late": waited.at_the_cut == Start::Clear,
                "still-started": waited.after == Start::Set,
                "scalar-kept": waited.memories.k == operands.k,
                "cleared-after-cycles": match waited.next {
                    Next::Cleared(cycles) => Some(cycles),
                    Next::Product { .. } | Next::Late => None,
                },
                "handler-runs-after": waited.runs,
                "next-right": right,
                "next-cycles": next_cycles,
            }));
        }
        cx.measure(format!("cut/{name}"), Value::Array(rows));
    }
    check(
        wrong == 0,
        format!("{wrong} calculation(s) right after the clock word's reset were wrong"),
    )
}

/// The interrupt of source 57 at the end of a long and of a short
/// calculation.
fn interrupt(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    for (work, name) in WORKS {
        let (operands, _) = drawn(&mut draw, work);
        let delivered = cx.call(
            Interrupted {
                calculate: Calculate {
                    source: Source::Reference240,
                    work,
                    operands,
                },
            },
            ANSWER,
        )?;
        cx.measure(
            format!("interrupt/{name}"),
            json!({
                "stale-runs": delivered.stale,
                "runs": delivered.runs,
                "cycles": delivered.cycles,
                "still-started": delivered.start == Start::Set,
            }),
        );
        check(
            delivered.runs == 1 && delivered.start == Start::Clear,
            format!("{name}: {delivered:?}"),
        )?;
    }
    Ok(())
}

/// One AES block from each source.
fn aes(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    for (source, name) in SOURCES {
        let (key, block) = (draw.block(), draw.block());
        let expected = reference::encrypted(key, block, RUNS);
        match cx.call(
            Encrypt {
                source,
                blocks: RUNS,
                key,
                block,
            },
            ANSWER,
        )? {
            Encrypted::Ended { least, most, block } if block == expected => cx.measure(
                format!("aes/{name}"),
                json!({ "blocks": RUNS, "least": least, "most": most }),
            ),
            other => return Err(Failure::Fail(format!("aes from {name}: {other:?}"))),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
