//! The ECC accelerator's facts on the stand, over the probe
//! `esp32s31-ecc-facts`. Every number the image answers is a measure of the
//! results file.
//!
//! A case fails when a result differs from the host's own curve, AES or hashes, when
//! a calculation does not end, and when a product after an operation that was
//! let go is wrong. The borders pass when answered: their table is the result.
#![forbid(unsafe_code)]

mod reference;

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Scenario, check};
use oer_hil_services_ecc_facts::{
    CLOCKED, Calculate, Calculated, Chain, Chained, Clocks, Compress, Compute, Computed, Derive,
    Derived, Encrypt, Encrypted, End, Find, Found, Hash, HashKind, Hashed, Look, Looked, Number,
    Operands, Operate, Operated, Operation, Parity, Point, Request, SoftwareWork, Source, Step,
    Stepped, Work,
};
use oer_portable_machine_riscv::HartCycles;
use oer_portable_values_counter::Ticks;
use oer_protocols_host_link_wire::Service as _;
use reference::{Draw, ONE, ORDER, PRIME, ZERO, minus_one, plus_one};
use serde_json::{Value, json};

const SCENARIO: Scenario = Scenario::new("ecc-facts", "esp32s31-ecc-facts", &[Request::KEYS]);

const CASES: [Case; 17] = [
    Case {
        name: "words-before-the-first-write",
        within: Duration::from_secs(120),
        run: words_before_the_first_write,
    },
    Case {
        name: "times",
        within: Duration::from_secs(120),
        run: times,
    },
    Case {
        name: "operands",
        within: Duration::from_secs(120),
        run: operands,
    },
    Case {
        name: "scalars",
        within: Duration::from_secs(120),
        run: scalars,
    },
    Case {
        name: "points",
        within: Duration::from_secs(120),
        run: points,
    },
    Case {
        name: "borders",
        within: Duration::from_secs(120),
        run: borders,
    },
    Case {
        name: "software",
        within: Duration::from_secs(120),
        run: software,
    },
    Case {
        name: "root-by-multiplications",
        within: Duration::from_secs(120),
        run: root_by_multiplications,
    },
    Case {
        name: "driver",
        within: Duration::from_secs(120),
        run: driver,
    },
    Case {
        name: "driver-roots",
        within: Duration::from_secs(120),
        run: driver_roots,
    },
    Case {
        name: "driver-borders",
        within: Duration::from_secs(120),
        run: driver_borders,
    },
    Case {
        name: "driver-let-go",
        within: Duration::from_secs(120),
        run: driver_let_go,
    },
    Case {
        name: "aes",
        within: Duration::from_secs(120),
        run: aes,
    },
    Case {
        name: "hashes",
        within: Duration::from_secs(120),
        run: hashes,
    },
    Case {
        name: "hashes-in-software",
        within: Duration::from_secs(120),
        run: hashes_in_software,
    },
    Case {
        name: "rounds-of-a-key",
        within: Duration::from_secs(120),
        run: rounds_of_a_key,
    },
    Case {
        name: "a-password-s-key",
        within: Duration::from_secs(120),
        run: password_key,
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

fn main() -> oer_hil_host_harness::Main {
    oer_hil_host_harness::main(&SCENARIO, &[oer_hil_host_harness::Group::any(&CASES)])
}

/// The device's cycles of one operation.
type Cycles = Ticks<HartCycles>;

/// The least, the greatest and the mean of a cell's cycles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Spread {
    count: u32,
    least: Cycles,
    most: Cycles,
    sum: Ticks<HartCycles, u64>,
}

impl Spread {
    const EMPTY: Self = Self {
        count: 0,
        least: Ticks::MAX,
        most: Ticks::ZERO,
        sum: Ticks::ZERO,
    };

    fn add(&mut self, cycles: Cycles) {
        self.count = self.count.saturating_add(1);
        self.least = self.least.min(cycles);
        self.most = self.most.max(cycles);
        self.sum = self.sum.saturating_add(cycles.wide());
    }

    fn value(self) -> Value {
        json!({
            "count": self.count,
            "least": self.least.count(),
            "most": self.most.count(),
            "mean": self.sum.count().checked_div(u64::from(self.count)),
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
                spread.add(Ticks::new(end.cycles));
            }
            cx.measure(format!("times/{source_name}/{work_name}"), spread.value());
        }
    }
    Ok(())
}

/// The looks of one sweep, a cycle apart, and the sweeps of a pair of operands.
const LOOKS: u16 = 400;
const SWEEPS: u16 = 8;
/// How long before the end that a poll saw the first look of a sweep is: some
/// reads of the status, each of which takes 66 cycles from the crystal.
const BEFORE: u32 = 320;
/// The most by which two pairs may differ: a cycle of the block from the
/// crystal, 25 ns, in the hart's.
const GRAIN: Cycles = Ticks::new(8);

/// The reads of a multiplication's raw status, over its sweeps: when it was
/// seen to run last, and when its end was seen first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Seen {
    latest_running: Cycles,
    earliest_ended: Cycles,
}

impl Seen {
    /// Before the first sweep.
    const NOTHING: Self = Self {
        latest_running: Ticks::ZERO,
        earliest_ended: Ticks::MAX,
    };
}

/// Whether both may end at one moment: neither was seen to run `GRAIN` and more
/// after the other was seen to have ended.
fn at_once(one: Seen, other: Seen) -> bool {
    let within = |ended: Cycles, running: Cycles| running <= ended.saturating_add(GRAIN);
    within(one.earliest_ended, other.latest_running)
        && within(other.earliest_ended, one.latest_running)
}

/// The operands whose times are compared: numbers of the field, as the driver
/// loads no others.
fn chosen(draw: &mut Draw) -> [(&'static str, Number, Number); 10] {
    let greatest = minus_one(&PRIME);
    let high = [0, 0, 0, 0, 0, 0, 0, 0x8000_0000];
    let dense = [
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        0,
    ];
    let [first, second, third, fourth] = core::array::from_fn(|_| draw.point().words().0);
    [
        ("zeros", ZERO, ZERO),
        ("zero-by-random", ZERO, first),
        ("random-by-zero", first, ZERO),
        ("ones", ONE, ONE),
        ("one-by-random", ONE, first),
        ("greatest", greatest, greatest),
        ("one-high-bit", high, high),
        ("dense", dense, dense),
        ("random-1", first, second),
        ("random-2", third, fourth),
    ]
}

/// Whether the time of a multiplication modulo p tells of its operands: each
/// pair's end is found to a cycle, and all are one moment.
fn operands(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    let pairs = chosen(&mut draw);
    for (source, source_name) in SOURCES {
        let polled = calculate(cx, source, Work::ModMultiply, Operands::default())?.cycles;
        let from = polled.saturating_sub(BEFORE);
        let mut ends = pairs.map(|_| Seen::NOTHING);
        for _ in 0..SWEEPS {
            for ((name, px, py), end) in pairs.iter().zip(&mut ends) {
                let look = Look {
                    source,
                    px: *px,
                    py: *py,
                    from,
                    runs: LOOKS,
                };
                let (running, ended) = match cx.call(look, ANSWER)? {
                    Looked::Ended {
                        latest_running: Some(running),
                        earliest_ended: Some(ended),
                    } => (Ticks::new(running), Ticks::new(ended)),
                    other => {
                        return Err(Failure::Fail(format!(
                            "{source_name}/{name} from {from}: {other:?}"
                        )));
                    }
                };
                end.latest_running = end.latest_running.max(running);
                end.earliest_ended = end.earliest_ended.min(ended);
            }
        }
        for ((name, ..), end) in pairs.iter().zip(&ends) {
            cx.measure(
                format!("operands/{source_name}/{name}"),
                json!({
                    "latest-running": end.latest_running.count(),
                    "earliest-ended": end.earliest_ended.count(),
                }),
            );
        }
        for ((name, ..), end) in pairs.iter().zip(&ends) {
            check(
                ends.iter().all(|other| at_once(*end, *other)),
                format!("{source_name}/{name} ends at a moment of its own: {ends:?}"),
            )?;
        }
    }
    Ok(())
}

/// How often each of the chosen products is made.
const TURNS: u16 = 16;
/// How often each point's is.
const POINT_TURNS: u16 = 4;

/// The products whose times are compared: one point by the scalars' borders, by those of few ones and of
/// many and by some at random, and other points by one of these.
fn products(draw: &mut Draw) -> [(&'static str, Operands); 11] {
    let points: [(Number, Number); 3] = core::array::from_fn(|_| draw.point().words());
    let randoms: [Number; 3] = core::array::from_fn(|_| draw.scalar());
    let ([first, second, third], [one, two, three]) = (points, randoms);
    let dense = [
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        0,
    ];
    [
        ("one", ONE, first),
        ("two", [2, 0, 0, 0, 0, 0, 0, 0], first),
        ("sparse", [1, 0, 0, 0, 1, 0, 0, 0], first),
        ("one-high-bit", [0, 0, 0, 0, 0, 0, 0, 0x8000_0000], first),
        ("dense", dense, first),
        ("greatest", minus_one(&ORDER), first),
        ("random-1", one, first),
        ("random-2", two, first),
        ("random-3", three, first),
        ("random-1-second-point", one, second),
        ("random-1-third-point", one, third),
    ]
    .map(|(name, k, (px, py))| {
        let operands = Operands {
            k,
            px,
            py,
            ..Operands::default()
        };
        (name, operands)
    })
}

/// What the time of a product tells of its scalar and its point, in the plain mode and in the one that is
/// called constant-time.
fn scalars(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let cells = products(&mut Draw::new());
    for (source, source_name) in SOURCES {
        for (work, name) in [
            (Work::Multiply, "plain"),
            (Work::MultiplyConstantTime, "constant-time"),
        ] {
            let mut spreads = cells.map(|_| Spread::EMPTY);
            // In turn, so that what drifts is no product's own.
            for _ in 0..TURNS {
                for ((_, operands), spread) in cells.iter().zip(&mut spreads) {
                    spread.add(Ticks::new(calculate(cx, source, work, *operands)?.cycles));
                }
            }
            for ((cell, _), spread) in cells.iter().zip(spreads) {
                cx.measure(
                    format!("scalars/{source_name}/{name}/{cell}"),
                    spread.value(),
                );
            }
        }
    }
    Ok(())
}

/// Points of a small y, each by its y and its x: a root of x^3 - 3 x + b - y^2 modulo p, computed apart.
/// The reference takes each only if it lies on the curve.
const LOW: [(u32, Number); 4] = [
    (
        1,
        [
            0xa50b_b96c,
            0x20a9_feb2,
            0x7e11_a9de,
            0x3cbd_d6b4,
            0x0909_2bc4,
            0x50f6_6362,
            0xf60d_05f7,
            0x09e7_8d4e,
        ],
    ),
    (
        4,
        [
            0x07e6_13ca,
            0xf30a_7a87,
            0x216f_d3c8,
            0x860e_d577,
            0x785c_0bfc,
            0x7cc2_16b6,
            0x9e2f_17b8,
            0x7faf_b72b,
        ],
    ),
    (
        5,
        [
            0xde8d_e1d7,
            0xb176_f692,
            0x8410_22ca,
            0x4cff_af35,
            0xeb34_5f84,
            0x0a92_738c,
            0x46cd_60d8,
            0xd732_5d76,
        ],
    ),
    (
        6,
        [
            0x8791_4a78,
            0x077d_5a71,
            0x8e3d_c5b2,
            0x9791_31e2,
            0x97d7_ab3f,
            0x731d_bdaf,
            0x1da3_1d68,
            0x9b21_c2de,
        ],
    ),
];

/// The random points of [`points`], and those of a small x.
const POINTS: usize = 64;
const SMALL: usize = 8;

/// Whether the time of a product in the constant-time mode tells of its point: one random scalar by random
/// points and by points of which a coordinate is small. From the crystal the products are to take one time, to the
/// cycle.
fn points(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    let k = draw.scalar();
    let mut cells = Vec::new();
    for number in 0..POINTS {
        cells.push((format!("random-{number}"), draw.point()));
    }
    let low = (0..).filter_map(|x| {
        let point = reference::Point::decompressed(&small(x), Parity::Even)?;
        Some((format!("x-{x}"), point))
    });
    cells.extend(low.take(SMALL));
    for (y, x) in &LOW {
        let point = reference::Point::of(x, &small(*y))
            .ok_or_else(|| Failure::Fail(format!("no point has the y {y} by the x given")))?;
        cells.push((format!("y-{y}"), point));
    }
    for (source, source_name) in SOURCES {
        let of = |point: &reference::Point| {
            let (px, py) = point.words();
            Operands {
                k,
                px,
                py,
                ..Operands::default()
            }
        };
        // The first calculation of a source finds the image's code out of the cache.
        if let Some((_, point)) = cells.first() {
            calculate(cx, source, Work::MultiplyConstantTime, of(point))?;
        }
        let mut spreads = vec![Spread::EMPTY; cells.len()];
        for _ in 0..POINT_TURNS {
            for ((_, point), spread) in cells.iter().zip(&mut spreads) {
                let end = calculate(cx, source, Work::MultiplyConstantTime, of(point))?;
                spread.add(Ticks::new(end.cycles));
            }
        }
        for ((cell, _), spread) in cells.iter().zip(&spreads) {
            cx.measure(format!("points/{source_name}/{cell}"), spread.value());
        }
        if source == Source::Crystal {
            let least = spreads.iter().map(|spread| spread.least).min();
            let most = spreads.iter().map(|spread| spread.most).max();
            check(
                least == most,
                format!(
                    "{source_name}: the products of one scalar take from {least:?} to {most:?}"
                ),
            )?;
        }
    }
    Ok(())
}

/// The number `value`.
const fn small(value: u32) -> Number {
    [value, 0, 0, 0, 0, 0, 0, 0]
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
                Computed::Ended { cycles, x, y } if (x, y) == expected => {
                    spread.add(Ticks::new(cycles))
                }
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
                    spread.add(Ticks::new(cycles));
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
            inverse.add(Ticks::new(end.cycles));
        }
        cx.measure(
            format!("root/{name}"),
            json!({ "multiplications": count, "cycles": spread.value() }),
        );
        cx.measure(format!("inverse/{name}"), inverse.value());
    }
    Ok(())
}

/// Runs of each cell of the driver.
const OPERATIONS: u16 = 64;

/// The kinds of the driver's operations.
#[derive(Clone, Copy, Debug)]
enum Kind {
    Multiply,
    Check,
    Add,
    Map,
    Decompress,
}

const KINDS: [(Kind, &str); 5] = [
    (Kind::Multiply, "multiply"),
    (Kind::Check, "check"),
    (Kind::Add, "add"),
    (Kind::Map, "map"),
    (Kind::Decompress, "decompress"),
];

fn given(point: reference::Point) -> Point {
    let (x, y) = point.words();
    Point { x, y }
}

/// An operation of `kind` drawn at random, and what it answers by the host's
/// curve.
fn asked(draw: &mut Draw, kind: Kind) -> (Operation, Option<Point>) {
    let (first, second) = (draw.point(), draw.point());
    match kind {
        Kind::Multiply => {
            let k = draw.scalar();
            let point = given(first);
            (
                Operation::Multiply { k, point },
                Some(given(first.times(&k))),
            )
        }
        Kind::Check => (Operation::Check(given(first)), Some(given(first))),
        Kind::Add => (
            Operation::Add {
                first: given(first),
                second: given(second),
            },
            Some(given(first.plus(&second))),
        ),
        Kind::Map => {
            let value = draw.value();
            (
                Operation::Map(value),
                Some(given(reference::Point::mapped(&value))),
            )
        }
        Kind::Decompress => {
            let x = draw.number();
            let parity = if x[0] & 1 == 0 {
                Parity::Even
            } else {
                Parity::Odd
            };
            (
                Operation::Decompress { x, parity },
                reference::Point::decompressed(&x, parity).map(given),
            )
        }
    }
}

fn operate(
    cx: &mut Cx<'_>,
    source: Source,
    operation: Operation,
    let_go: Option<u16>,
) -> Result<Operated, Failure> {
    cx.call(
        Operate {
            source,
            operation,
            let_go,
        },
        ANSWER,
    )
}

/// `operation` by the driver to its end: its cycles, its answer `expected`.
fn operated(
    cx: &mut Cx<'_>,
    source: Source,
    (operation, expected): (Operation, Option<Point>),
) -> Result<Cycles, Failure> {
    match operate(cx, source, operation, None)? {
        Operated::Ended { cycles, point } if point == expected => Ok(Ticks::new(cycles)),
        other => Err(Failure::Fail(format!(
            "{operation:?} from {source:?}: {other:?}, not {expected:?}"
        ))),
    }
}

/// Each operation of the contract by the driver, with its interrupt, from each
/// source: its time, and its answer the host's.
fn driver(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    for (source, source_name) in SOURCES {
        for (kind, name) in KINDS {
            let mut spread = Spread::EMPTY;
            let mut points = 0_u16;
            for _ in 0..OPERATIONS {
                let asked = asked(&mut draw, kind);
                points = points.saturating_add(u16::from(asked.1.is_some()));
                spread.add(operated(cx, source, asked)?);
            }
            cx.measure(
                format!("driver/{source_name}/{name}"),
                json!({ "points": points, "cycles": spread.value() }),
            );
        }
    }
    Ok(())
}

/// Decompressions of [`driver_roots`]: some two seconds of them.
const ROOTS: u16 = 300;

/// One operation alone, a chain of 268 modular multiplications, over and over
/// from the reference: what a profile (`--profile`) tells of a multiplication's
/// time is not mixed with another's.
fn driver_roots(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    let mut spread = Spread::EMPTY;
    for _ in 0..ROOTS {
        let asked = asked(&mut draw, Kind::Decompress);
        spread.add(operated(cx, Source::Reference240, asked)?);
    }
    cx.measure("driver-roots", spread.value());
    Ok(())
}

/// Where the contract's answer is none, or one point twice.
fn driver_borders(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    let point = draw.point();
    let (first, opposite) = (given(point), given(point.negated()));
    let off = Point {
        y: plus_one(&first.y),
        ..first
    };
    let sum = |second| Operation::Add { first, second };
    let even = |x| Operation::Decompress {
        x,
        parity: Parity::Even,
    };
    for (source, _) in SOURCES {
        for asked in [
            (sum(first), Some(given(point.plus(&point)))),
            (sum(opposite), None),
            (Operation::Check(off), None),
            (even(PRIME), None),
            (even([u32::MAX; 8]), None),
        ] {
            operated(cx, source, asked)?;
        }
    }
    Ok(())
}

/// The places an operation is let go at, in microseconds from its start.
const LET_GO: [u16; 7] = [50, 100, 200, 500, 1_000, 2_000, 5_000];

/// An operation let go in its middle, and a known product after it.
fn driver_let_go(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    for (kind, name) in [(Kind::Multiply, "multiply"), (Kind::Map, "map")] {
        let mut let_go = Vec::new();
        for micros in LET_GO {
            let (operation, expected) = asked(&mut draw, kind);
            match operate(cx, Source::Reference240, operation, Some(micros))? {
                Operated::LetGo => let_go.push(micros),
                Operated::Ended { point, .. } if point == expected => {}
                other => return Err(Failure::Fail(format!("{name} at {micros} us: {other:?}"))),
            }
            let known = asked(&mut draw, Kind::Multiply);
            operated(cx, Source::Reference240, known)?;
        }
        check(
            let_go.len() > 3,
            format!("{name}: let go at {let_go:?} us alone"),
        )?;
        cx.measure(format!("let-go/{name}"), json!(let_go));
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

const HASHES: [(HashKind, &str); 2] = [(HashKind::Sha1, "sha1"), (HashKind::Sha256, "sha256")];

/// A message of [`RUNS`] equal blocks by each hash, from both sources at each protection level of
/// their clock, a block of the other hash between every two.
fn hashes(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    for (source, from) in SOURCES {
        for level in 0..=3 {
            for (kind, name) in HASHES {
                let (block, between) = (draw.message(), draw.message());
                let other = match kind {
                    HashKind::Sha1 => HashKind::Sha256,
                    HashKind::Sha256 => HashKind::Sha1,
                };
                let asked = Hash {
                    source,
                    level,
                    kind,
                    blocks: RUNS,
                    block,
                    between,
                };
                let cell = format!("{name}/{from}/level-{level}");
                match cx.call(asked, ANSWER)? {
                    Hashed::Ended(end)
                        if end.state.starts_with(&reference::hashed(kind, block, RUNS))
                            && end
                                .between
                                .starts_with(&reference::hashed(other, between, 1)) =>
                    {
                        cx.measure(
                            format!("hash/{cell}"),
                            json!({
                                "blocks": RUNS,
                                "first": end.first,
                                "next": [end.next.least, end.next.most],
                                "whole": [end.whole.least, end.whole.most],
                                "seen-busy": end.seen_busy,
                                "erased-state-and-block": end.erased,
                            }),
                        );
                    }
                    answer => return Err(Failure::Fail(format!("{cell}: {answer:x?}"))),
                }
            }
        }
    }
    Ok(())
}

/// The same by the crates on the hart.
fn hashes_in_software(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    for (kind, name) in HASHES {
        let block = draw.message();
        let told = cx.call(
            Compress {
                kind,
                blocks: RUNS,
                block,
            },
            ANSWER,
        )?;
        if !told
            .state
            .starts_with(&reference::hashed(kind, block, RUNS))
        {
            return Err(Failure::Fail(format!("{name}: {told:x?}")));
        }
        cx.measure(
            format!("hash/{name}/software"),
            json!({ "blocks": RUNS, "cycles": [told.cycles.least, told.cycles.most] }),
        );
    }
    Ok(())
}

/// Rounds of a password's key from both sources, of a block the first five words written alone
/// and of a state five: the last words are the host's only where the rest of the block stays and
/// the state's other three are not read.
fn rounds_of_a_key(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    for (source, from) in SOURCES {
        let [inner, outer, first] = core::array::from_fn(|_| draw.words());
        let tail = draw.words();
        let asked = Step {
            source,
            rounds: RUNS,
            inner,
            outer,
            first,
            tail,
        };
        match cx.call(asked, ANSWER)? {
            Stepped::Ended {
                cycles,
                last,
                message_stays,
            } if last == reference::rounds([inner, outer], first, tail, RUNS) => cx.measure(
                format!("key-round/{from}"),
                json!({
                    "rounds": RUNS,
                    "cycles": [cycles.least, cycles.most],
                    "message-stays": message_stays,
                }),
            ),
            answer => return Err(Failure::Fail(format!("{from}: {answer:x?}"))),
        }
    }
    Ok(())
}

/// The whole key of a password by the product's SHA driver, from both sources, in turns of
/// sixteen rounds and of all: the host's key, and the host's code by SHA-256.
fn password_key(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut draw = Draw::new();
    let octets = |words: [u32; 4]| {
        let mut octets = [0; 16];
        for (octet, value) in octets
            .iter_mut()
            .zip(words.into_iter().flat_map(u32::to_le_bytes))
        {
            *octet = value;
        }
        octets
    };
    for (source, from) in SOURCES {
        for turn in [16, 4095] {
            let password = octets(draw.words());
            let mut ssid = [0; 32];
            for (part, given) in ssid
                .chunks_mut(16)
                .zip([octets(draw.words()), octets(draw.words())])
            {
                part.copy_from_slice(&given);
            }
            let asked = Derive {
                source,
                password,
                ssid,
                turn,
            };
            let expected = reference::password_key(&password, &ssid);
            match cx.call(asked, ANSWER)? {
                Derived::Ended {
                    cycles,
                    longest,
                    key,
                    code,
                } if (key, code) == expected => cx.measure(
                    format!("password-key/{from}/{turn}"),
                    json!({ "cycles": cycles, "longest-loan": longest }),
                ),
                answer => return Err(Failure::Fail(format!("{from}, {turn}: {answer:x?}"))),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
