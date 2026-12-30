//! The pair of `rcUpdateRate`: the vendor's evaluation of the rate of frames sent
//! alone, against ours, `RateControlState::evaluate`.
//!
//! The vendor's controller is laid as memory, by the offsets its functions use, with
//! the records of an HE link, whose `adaptive` octet they write. What the vendor does
//! besides its state is left out by its calls ([`PAIR`]'s `answered`): the noise floor
//! it reads for the sounding report's rate, and that rate, which ours chooses for
//! itself.
//!
//! SOURCE: Blobray `function-records` of `rcUpdateRate`, `rcUpSched`, `rcLowerSched`,
//! `rcClearCurSched`, `TRC_PER_IS_GOOD` and `rssi_margin` on `pin:esp32s31/libpp`.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_journal_run::run::Answered;
use oer_analysis_riscv_execute::{Contents, Memory, Reg, Segment};
use oer_portable_machine_model::JournalLog;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_address_space::{Address, Image as Space};
use oer_portable_values_bounded::bits::U32;
use oer_protocols_ieee80211_wire::power::Snr;
use oer_soc_espressif_family_radio_ieee80211_policy::rate_control::{
    Aggregates, Judged, Last, RateControlState, RateScheduleState, Standing, SuccessShare,
};
use oer_soc_espressif_family_radio_ieee80211_policy::rate_record::{
    RateScheduleKind, RateScheduleRef, RecordIndex,
};
use oer_soc_espressif_family_radio_ieee80211_policy::rate_schedule::{
    rate_schedule, schedule_state,
};

use super::{Devices, Made, Pair, Start, Step, Structures};
use crate::within;

/// The vendor's clock, which is what every word reads: its microseconds as the next
/// frame's schedule is picked.
const NOW: Instant = Instant::from_micros(0x1000_0000);

/// The same as the word that he reads.
const NOW_WORD: u32 = word(NOW);

/// The word of the vendor's clock at `at`, its low 32 bits.
const fn word(at: Instant) -> u32 {
    U32::<32>::field_u64::<0>(at.as_micros()).get()
}

/// A controller of an HE link before its evaluation, and when it is evaluated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    /// The record in use, and how it was come to.
    index: RecordIndex,
    standing: Standing,
    /// The share found before.
    share: Judged,
    /// The ends since, with the transmissions they took.
    ends: u32,
    transmissions: u32,
    snr: Snr,
    raise_after: Duration,
    /// How long before [`NOW`] each was.
    evaluated: Duration,
    raised: Duration,
    lowered: Duration,
    /// The aggregates' record and their evaluation.
    aggregates: Option<(RecordIndex, Duration)>,
    /// How long before [`NOW`] the last exchange ended.
    pause: Duration,
}

impl Case {
    /// A controller at `index` whose ACKs have `snr`.
    pub(super) const fn at(index: RecordIndex, snr: Snr) -> Self {
        Self { index, snr, ..GOOD }
    }
}

/// `parts` of the 128.
const fn share(parts: u8) -> Judged {
    Judged::Share(SuccessShare::of_parts(parts))
}

/// A hundred ends, each at its first transmission, on a record of the middle.
const GOOD: Case = Case {
    index: RecordIndex::constant::<5>(),
    standing: Standing::Settled,
    share: share(120),
    ends: 100,
    transmissions: 100,
    snr: Snr::new(26),
    raise_after: Duration::from_micros(500_000),
    evaluated: Duration::from_micros(200_000),
    raised: Duration::from_micros(900_000),
    lowered: Duration::from_micros(900_000),
    aggregates: None,
    pause: Duration::from_micros(0),
};
/// Half of the transmissions lost, on a record that is tried.
const BAD: Case = Case {
    standing: Standing::Trial,
    share: share(60),
    transmissions: 200,
    raised: Duration::from_micros(200_000),
    ..GOOD
};

const CASES: [Case; 21] = [
    GOOD,
    // The fastest already: what was found is forgotten all the same.
    Case {
        index: RecordIndex::constant::<0>(),
        ..GOOD
    },
    // The wait since the last raise is not over.
    Case {
        raised: Duration::from_micros(400_000),
        ..GOOD
    },
    Case {
        raised: Duration::from_micros(400_000),
        standing: Standing::Trial,
        raise_after: Duration::from_micros(2_000_000),
        ..GOOD
    },
    // The first of a record, above and below its start value.
    Case {
        share: Judged::Unjudged,
        ..GOOD
    },
    Case {
        share: Judged::Unjudged,
        transmissions: 190,
        ..GOOD
    },
    // Not due: too few ends, too little time.
    Case { ends: 99, ..GOOD },
    Case {
        evaluated: Duration::from_micros(124_999),
        ..GOOD
    },
    Case {
        evaluated: Duration::from_micros(125_000),
        ..GOOD
    },
    BAD,
    // Raised a moment ago: it waits longer and stays.
    Case {
        raised: Duration::from_micros(125_000),
        ..BAD
    },
    Case {
        raised: Duration::from_micros(125_000),
        raise_after: Duration::from_micros(4_000_000),
        ..BAD
    },
    // A good signal gives some of the share back.
    Case {
        snr: Snr::new(60),
        share: share(70),
        transmissions: 160,
        ..BAD
    },
    // A settled record below its threshold, at an evaluation that judges none.
    Case {
        standing: Standing::Settled,
        ..BAD
    },
    // The aggregates' record: newer, a little behind, and before ours.
    Case {
        ends: 5,
        aggregates: Some((RecordIndex::constant::<2>(), Duration::from_micros(10_000))),
        ..GOOD
    },
    Case {
        ends: 5,
        aggregates: Some((RecordIndex::constant::<8>(), Duration::from_micros(100_000))),
        ..GOOD
    },
    Case {
        ends: 5,
        aggregates: Some((RecordIndex::constant::<8>(), Duration::from_micros(300_000))),
        ..GOOD
    },
    // A pause behind the last end: ours was due as it ended,
    Case {
        pause: Duration::from_micros(50_000),
        ..GOOD
    },
    // and was not, so that the vendor moves a frame earlier.
    Case {
        evaluated: Duration::from_micros(1_000_000),
        raised: Duration::from_micros(2_000_000),
        lowered: Duration::from_micros(2_000_000),
        pause: Duration::from_micros(900_000),
        ..GOOD
    },
    Case {
        evaluated: Duration::from_micros(1_000_000),
        raised: Duration::from_micros(950_000),
        pause: Duration::from_micros(900_000),
        ..BAD
    },
    // A signal below the noise, and a share short of the record's threshold, 96.
    Case {
        snr: Snr::new(-1),
        share: share(90),
        transmissions: 142,
        ..BAD
    },
];

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "rate-evaluated",
    vendor: "rcUpdateRate",
    ours: "oer_soc_espressif_family_radio_ieee80211_policy::rate_control::RateControlState::evaluate",
    start: Start::MacInstalled,
    first: None,
    arguments: |_| vec![(Reg::A0, CONTROLLER.get())],
    structures: Some(Structures { given, left }),
    pointers: &super::mac_start::OPERATING_SYSTEM,
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::Its {
        fills: &[NOW_WORD],
        why: "every word is the vendor's clock, which the case's times count from",
    },
    models: super::as_written,
    run_ours,
    answered: &[
        ("read_hw_noisefloor", Answered::By(0)),
        ("trc_set_bf_report_rate", Answered::By(0)),
    ],
    differences: &[
        "it is evaluated as an exchange ends, not as the next frame is picked",
        "an SNR below zero gives nothing of the share back",
        "each peer counts its own evaluations",
    ],
    expected: super::Expected::Case(expected),
};

/// The vendor's controller, its table of records and the function that finds a rate's
/// place in it.
pub(super) const CONTROLLER: Address<Space> = Address::new(0xfff8_0000);
const RECORDS: Address<Space> = Address::new(0xfff7_0000);
const PLACE_OF_RATE: Address<Space> = Address::new(0xfff6_0000);
const RECORD_BYTES: u32 = 12;
const LAST_RECORD: RecordIndex = RecordIndex::constant::<13>();
/// The aggregates' state in which they are evaluated (`+16`).
const AGGREGATES_RUN: u8 = 2;
const AGGREGATES_REST: u8 = 4;

/// What of the controller is compared, by its offset and its octets.
const FIELDS: [(&str, u32, u32); 8] = [
    ("the share", 30, 1),
    ("the transmissions", 44, 4),
    ("the exchanges", 48, 4),
    ("lowered", 52, 4),
    ("raised", 56, 4),
    ("evaluated", 60, 4),
    ("the ends", 64, 4),
    ("the wait", 96, 4),
];
const INDEX: &str = "the record";
const STANDING: &str = "its standing";

pub(super) fn record(index: RecordIndex) -> Option<RateScheduleRef> {
    rate_schedule(RateScheduleKind::Dot11Ax, index)
}

/// The vendor's word of what was `length` before [`NOW`].
fn ago(length: Duration) -> u32 {
    word(before_now(length))
}

/// [`NOW`] less `length`, which no case has longer than the clock runs.
fn before_now(length: Duration) -> Instant {
    NOW.checked_sub(length).unwrap_or(Instant::EPOCH)
}

pub(super) fn given(case: Case) -> Vec<Segment> {
    let records: Vec<u8> = (0..16)
        .filter_map(RecordIndex::try_from_byte)
        .filter_map(|index| {
            let mut octets = *record(index)?.record();
            if index == case.index && case.standing == Standing::Trial {
                let [.., adaptive] = &mut octets;
                *adaptive = 1;
            }
            Some(octets)
        })
        .flatten()
        .collect();
    let place = |index: RecordIndex| {
        RECORDS
            .get()
            .wrapping_add(u32::from(index.to_u8()).wrapping_mul(RECORD_BYTES))
    };
    let (taken, state, evaluated) = match case.aggregates {
        Some((index, evaluated)) => (index, AGGREGATES_RUN, ago(evaluated)),
        None => (RecordIndex::FIRST, AGGREGATES_REST, 0),
    };
    let mut controller: Vec<(usize, Vec<u8>)> = vec![
        (1, vec![case.snr.db().cast_unsigned()]),
        // The rank that a record has to be above for the controller to go up from it.
        (4, vec![0]),
        (5, vec![LAST_RECORD.to_u8()]),
        (15, super::unused(1).to_vec()),
        (16, vec![state]),
        (30, vec![parts(case.share)]),
    ];
    for (offset, word) in [
        (44, case.transmissions),
        (48, case.ends),
        (52, ago(case.lowered)),
        (56, ago(case.raised)),
        (60, ago(case.evaluated)),
        (64, case.ends),
        (80, evaluated),
        (96, case.raise_after.record_micros()),
        (100, place(case.index)),
        (116, RECORDS.get()),
        (120, PLACE_OF_RATE.get()),
    ] {
        controller.push((offset, word.to_le_bytes().to_vec()));
    }
    let controller: Vec<(usize, &[u8])> = controller
        .iter()
        .map(|(offset, octets)| (*offset, octets.as_slice()))
        .collect();
    // `addi a0, zero, taken; ret`.
    let place_of_rate = [
        &(u32::from(taken.to_u8()) << 20 | 0x513).to_le_bytes()[..],
        &0x8082_u16.to_le_bytes(),
    ]
    .concat();
    let mut segments = super::mac_start::operating_system();
    segments.extend([
        super::structure(CONTROLLER, &controller),
        Segment::new(RECORDS, Contents::Data(records)),
        Segment::new(PLACE_OF_RATE, Contents::Code(place_of_rate)),
    ]);
    segments
}

/// The octet of a share, zero for none.
fn parts(share: Judged) -> u8 {
    match share {
        Judged::Unjudged => 0,
        Judged::Share(share) => share.parts(),
    }
}

/// The steps of a controller: its record, how it was come to, and [`FIELDS`].
fn steps(record: u8, trial: bool, fields: [u32; FIELDS.len()]) -> Vec<Step> {
    let octet = |of, octet| Step::Left { of, octet };
    let mut steps = vec![octet(INDEX, record), octet(STANDING, u8::from(trial))];
    for ((of, _, length), word) in FIELDS.into_iter().zip(fields) {
        let length = usize::try_from(length).unwrap_or(0);
        steps.extend(
            word.to_le_bytes()
                .into_iter()
                .take(length)
                .map(|value| octet(of, value)),
        );
    }
    steps
}

fn left(memory: &Memory) -> Vec<Step> {
    let held = |at: Address<Space>, length: u32| {
        let mut word = [0; 4];
        let octets = within::read(memory, at, length).unwrap_or_default();
        for (to, from) in word.iter_mut().zip(octets) {
            *to = from;
        }
        u32::from_le_bytes(word)
    };
    let field = |offset| Address::new(CONTROLLER.get().wrapping_add(offset));
    let at = held(field(100), 4);
    let record = at.wrapping_sub(RECORDS.get()) / RECORD_BYTES;
    let adaptive = held(Address::new(at.wrapping_add(11)), 1);
    steps(
        u8::try_from(record).unwrap_or(u8::MAX),
        adaptive & 1 != 0,
        FIELDS.map(|(_, offset, length)| held(field(offset), length)),
    )
}

/// Ours: the same controller, evaluated as its last exchange ended.
fn run_ours<'c>(
    case: Case,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let (current, floor) = record(case.index)
        .zip(record(LAST_RECORD))
        .ok_or("the link has the record")?;
    let mut state = RateControlState {
        judged: case.share,
        exchanges: case.ends,
        transmissions: case.transmissions,
        completed: case.ends,
        evaluated: Last::At(before_now(case.evaluated)),
        raised: Last::At(before_now(case.raised)),
        lowered: Last::At(before_now(case.lowered)),
        raise_after: case.raise_after,
        current_schedule: RateScheduleState {
            reference: current,
            retry_limit: schedule_state(current).retry_limit,
            standing: case.standing,
        },
        ..RateControlState::new(current, RecordIndex::constant::<0>(), floor)
    };
    let aggregates = case.aggregates.and_then(|(index, evaluated)| {
        Some(Aggregates {
            evaluated: before_now(evaluated),
            schedule: record(index)?,
        })
    });
    state.evaluate(before_now(case.pause), Some(case.snr), aggregates);
    let micros = |last| match last {
        Last::At(at) => word(at),
        Last::Never => 0,
    };
    Ok(Made {
        begins: 0,
        entries: log.entries().len(),
        left: steps(
            state.current_schedule.reference.index().to_u8(),
            state.current_schedule.standing == Standing::Trial,
            [
                parts(state.judged).into(),
                state.transmissions,
                state.exchanges,
                micros(state.lowered),
                micros(state.raised),
                micros(state.evaluated),
                state.completed,
                state.raise_after.record_micros(),
            ],
        ),
    })
}

/// How ours differs, computed from the vendor's steps: the vendor's, but
///
/// 1. **it is evaluated as an exchange ends** (`rcGetSched+0x4a` asks as the next frame is
///    picked). So what the vendor dates [`NOW`] is dated by the last end, and an evaluation
///    that was not due then is not made: ours is behind the vendor by the first frame
///    past a pause, whose own end makes it. The engine asks for a frame's plan several
///    times, and a question changes nothing (the architect's word, 2026-12-26).
///
/// 2. **an SNR below zero gives nothing of the share back** ([`super::rate_good`], by whose
///    reason and `SOURCE:`). The case's trial, which the vendor settles by it, is lowered.
///
/// 3. **each peer counts its own evaluations**, of which a settled record is judged at every fourth;
///    the vendor has one count for all. No case shows it, for each has one peer. SOURCE: the
///    owner's word, 2026-12-26.
///
/// The reads of the clock are the vendor's own way to the time that ours is given.
fn expected(case: Case, vendor: &[Step]) -> Vec<Step> {
    let ended = ago(case.pause);
    if case.snr.db() < 0 {
        return steps(
            case.index.to_u8().saturating_add(1),
            false,
            [0, 0, 0, NOW_WORD, ago(case.raised), NOW_WORD, 0, 500_000],
        );
    }
    let due = Duration::from_micros(125_000);
    let is_early = case
        .evaluated
        .checked_sub(case.pause)
        .is_some_and(|since| since.is_shorter_than(due));
    if is_early && case.pause != Duration::from_micros(0) {
        return steps(
            case.index.to_u8(),
            case.standing == Standing::Trial,
            [
                parts(case.share).into(),
                case.transmissions,
                case.ends,
                ago(case.lowered),
                ago(case.raised),
                ago(case.evaluated),
                case.ends,
                case.raise_after.record_micros(),
            ],
        );
    }
    let left: Vec<Step> = vendor
        .iter()
        .copied()
        .filter(|step| !matches!(step, Step::Access(_)))
        .collect();
    let mut expected = Vec::new();
    for field in left.chunk_by(|one, two| of(one) == of(two)) {
        let now = NOW_WORD.to_le_bytes();
        let is_now = field.len() == now.len()
            && field.iter().zip(now).all(
                |(step, octet)| matches!(step, Step::Left { octet: held, .. } if *held == octet),
            );
        if is_now && let Some(of) = field.first().and_then(of) {
            expected.extend(ended.to_le_bytes().map(|octet| Step::Left { of, octet }));
        } else {
            expected.extend_from_slice(field);
        }
    }
    expected
}

const fn of(step: &Step) -> Option<&'static str> {
    match step {
        Step::Left { of, .. } => Some(of),
        _ => None,
    }
}
