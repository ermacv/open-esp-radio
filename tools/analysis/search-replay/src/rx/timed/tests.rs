use super::*;

/// A shared baseband search at `index` with one round of `attempts`
/// (power, activity, end µs low bits), cycles 9 120 each, and its end.
fn search(index: u32, attempts: &[(u16, u16, u32)]) -> Vec<u32> {
    let mut words = vec![3 | index << 16, 0, 4, 0];
    for (power, activity, end) in attempts {
        words.extend([
            5 | u32::from(*power) << 16,
            0,
            7 | u32::from(*activity) << 16,
            9120,
            9,
            20,
            10,
            *end,
        ]);
    }
    words.extend([6 | 1 << 8, 0]);
    words
}

fn json(value: &impl serde::Serialize) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

#[test]
fn a_time_widens_to_the_count_nearest_its_reading() {
    assert_eq!(widen(5, 0x1_0000_0000), 0x1_0000_0005);
    assert_eq!(widen(0xffff_fff0, 0x1_0000_0010), 0xffff_fff0);
    assert_eq!(widen(0x10, 0x1_ffff_fff0), 0x2_0000_0010);
}

#[test]
fn a_journal_reads_into_timed_attempts_with_their_estimates_end() {
    // A baseband round of three attempts: quiet low, then high power eight
    // times would be exhausted; here 20 then 10 split as two quiet ones.
    let mut pass = search(7, &[(20, 0, 1000), (10, 3, 1050)]);
    pass.push(0);
    let attempts = attempts(&json(&vec![pass]), 0).unwrap();
    assert_eq!(attempts.len(), 2);
    let [first, second] = attempts.as_slice() else {
        panic!("two attempts")
    };
    assert_eq!(
        first.gain,
        Gain {
            stage: Stage::Baseband,
            bank: Bank::Shared,
            index: 7
        }
    );
    assert_eq!(
        (first.attempt.power, first.activity, first.end),
        (20, 0, 1000)
    );
    assert_eq!(
        (second.activity, second.cycles, second.samples),
        (3, 9120, 20)
    );
    assert_eq!(first.ended, Some(Ended::Quiet));
    assert_eq!(second.ended, Some(Ended::Quiet));
}

#[test]
fn a_journal_that_lost_points_or_misplaces_one_is_refused() {
    let mut lost = search(7, &[(20, 0, 1000)]);
    lost.push(3);
    assert_eq!(
        attempts(&json(&vec![lost]), 0),
        Err(Refusal::Dropped {
            what: "a receiver's journal",
            dropped: 3
        })
    );
    let outside = vec![5_u32, 0, 0];
    assert_eq!(
        attempts(&json(&vec![outside]), 0),
        Err(Refusal::Outside { pass: 0 })
    );
    let bank = vec![3 | 2 << 8, 0, 0];
    assert_eq!(
        attempts(&json(&vec![bank]), 0),
        Err(Refusal::Bank { pass: 0, bank: 2 })
    );
    assert_eq!(
        attempts(&json(&vec![Vec::<u32>::new()]), 0),
        Err(Refusal::Uncounted {
            what: "a receiver's journal"
        })
    );
}

#[test]
fn turns_pair_into_bursts_and_an_off_needs_its_on() {
    let turns = vec![0x10b_u32, 100, 11, 150, 0x10b, 200, 11, 250, 0];
    assert_eq!(
        bursts(&json(&turns), 0).unwrap(),
        [Burst { on: 100, off: 150 }, Burst { on: 200, off: 250 }]
    );
    assert_eq!(bursts(&json(&vec![11_u32, 150, 0]), 0), Err(Refusal::Turn));
}

fn reading(receiver: u64, sender: u64, host: u64) -> serde_json::Value {
    serde_json::json!({
        "receiver": {"board": receiver, "host_before": host, "host_after": host.saturating_add(20)},
        "sender": {"board": sender, "host_before": host.saturating_add(20), "host_after": host.saturating_add(40)},
    })
}

#[test]
fn the_clocks_give_a_line_of_offsets_and_its_bound() {
    // Receiver read at host 10 (board 1 000), sender at host 30 (board
    // 5 020): offset 4 000. Sixty seconds on, the sender has gained 6 ms.
    let clocks = clocks(&json(&vec![
        reading(1_000, 5_020, 0),
        reading(60_001_000, 60_011_020, 60_000_000),
    ]))
    .unwrap();
    assert_eq!(
        clocks.readings,
        [paired(1_000, 5_000), paired(60_001_000, 60_011_000)]
    );
    assert_eq!(clocks.bound(), 20);
    // Halfway, the line's offset is halfway: 7 000.
    assert_eq!(
        clocks.sender_line(DomainInstant::from_micros(30_001_000)),
        30_008_000
    );
    assert_eq!(clocks.near(), paired(1_000, 5_000));
}

/// A reading of the receiver's instant and the sender's.
const fn paired(receiver: u64, sender: u64) -> Paired {
    Paired {
        receiver: DomainInstant::from_micros(receiver),
        sender: DomainInstant::from_micros(sender),
    }
}

#[test]
fn a_reading_that_puts_the_sender_before_its_epoch_is_refused() {
    // The sender's board reads 10 at host 100, the receiver's at host 0:
    // the sender's instant at the receiver's reading would be -90.
    let early = serde_json::json!({
        "receiver": {"board": 1_000, "host_before": 0, "host_after": 0},
        "sender": {"board": 10, "host_before": 100, "host_after": 100},
    });
    assert_eq!(
        clocks(&json(&vec![early, reading(1_000, 5_020, 0)])),
        Err(Refusal::SenderBeforeEpoch)
    );
}

/// Bursts of 50 ms every 100 ms, and attempts every 5 ms at a telling gain
/// whose activity follows the bursts when the receiver's clock is shifted
/// by `true_shift` from the host's line.
fn bursty(true_shift: i64) -> (Clocks, Vec<Burst>, Vec<Timed>) {
    let clocks = Clocks {
        readings: [paired(0, 1_000_000), paired(60_000_000, 61_000_000)],
        bound: [25_000, 25_000],
    };
    let bursts: Vec<Burst> = (0..20_u64)
        .map(|n| Burst {
            on: n.saturating_mul(100_000).saturating_add(1_000_000),
            off: n.saturating_mul(100_000).saturating_add(1_050_000),
        })
        .collect();
    let gain = Gain {
        stage: Stage::Baseband,
        bank: Bank::Shared,
        index: 7,
    };
    let attempts = (0..300_u64)
        .map(|n| {
            let end = n.saturating_mul(5_000).saturating_add(20_000);
            let sender = i64::try_from(end)
                .unwrap()
                .saturating_add(1_000_000)
                .saturating_add(true_shift);
            let on = Scale::on(&bursts, sender);
            Timed {
                pass: usize::try_from(n / 30).unwrap(),
                gain,
                attempt: Attempt {
                    i: 0,
                    q: 0,
                    power: if on { 50 } else { 10 },
                },
                activity: if on { 9 } else { 0 },
                cycles: 9_120,
                samples: 20,
                end,
                ended: Some(if on { Ended::Exhausted } else { Ended::Quiet }),
            }
        })
        .collect();
    (clocks, bursts, attempts)
}

#[test]
fn the_fit_finds_the_shift_the_attempts_were_made_at() {
    let (clocks, bursts, attempts) = bursty(3_000);
    let activity = fit_activity(&clocks, &bursts, &attempts);
    let (best, first, last) = activity.best().unwrap();
    assert_eq!(best, 0);
    assert!(first <= 3_000 && 3_000 <= last, "{first}..{last}");
    let power = fit_power(&clocks, &bursts, &attempts);
    let (_, first, last) = power.best().unwrap();
    assert!(first <= 3_000 && 3_000 <= last, "{first}..{last}");
}

#[test]
fn a_reading_counts_what_it_saw_by_where_it_fell() {
    let (clocks, bursts, attempts) = bursty(3_000);
    let scale = Scale {
        clocks,
        bursts: &bursts,
        shift: 3_000,
        margin: 1_000,
    };
    let read = readings(
        &scale,
        &attempts,
        Gain {
            stage: Stage::Baseband,
            bank: Bank::Shared,
            index: 7,
        },
        1,
    );
    // Ten passes; the activity follows the bursts exactly, so a reading in
    // a burst is busy and one in silence is not.
    assert_eq!(read.first.burst + read.first.silence + read.first.edge, 10);
    assert_eq!(read.first.burst_busy, read.first.burst);
    assert_eq!(read.first.silence_busy, 0);
    assert_eq!(read.runs.silence_busy, 0);
    assert_eq!(read.runs.burst_busy, read.runs.burst);
    assert_eq!(read.cycles_time, Some(DomainDuration::from_micros(28)));
}

#[test]
fn a_pass_counts_its_lost_attempts_and_their_time() {
    let (clocks, bursts, attempts) = bursty(3_000);
    let scale = Scale {
        clocks,
        bursts: &bursts,
        shift: 3_000,
        margin: 1_000,
    };
    let costs = costs(&scale, &attempts);
    assert_eq!(costs.len(), 10);
    let all_lost = costs.iter().fold(0, |sum: usize, cost| sum + cost.lost);
    let all_on = attempts
        .iter()
        .filter(|attempt| attempt.ended == Some(Ended::Exhausted))
        .count();
    assert_eq!(all_lost, all_on);
    // Each lost attempt but a pass's first is 5 ms after the one before.
    let first = costs.first().unwrap();
    assert_eq!(first.span.as_micros(), 29 * 5_000 + 28);
    assert!(costs.iter().all(|cost| cost.place == PassPlace::Across));
}

#[test]
fn the_report_names_its_five_points() {
    let (clocks, bursts, attempts) = bursty(3_000);
    let text = report(&clocks, &bursts, &attempts, &[Some(3_200_000)]);
    for heading in [
        "1. The common scale",
        "2. Each attempt",
        "3. A reading of k attempts",
        "4. What an attempt and a pass cost",
        "5. What the record cannot say",
    ] {
        assert!(text.contains(heading), "{heading}");
    }
    // The scale is the activity's fit, whose best shifts hold the true one.
    let centre = fit_activity(&clocks, &bursts, &attempts).centre().unwrap();
    assert!(text.contains(&format!(
        "The scale used: the host's line {} ms",
        signed_milli(centre)
    )));
}

/// A reading of several attempts is busy when one of them saw activity:
/// two attempts in one burst, the first quiet and the second active, read
/// as one reading of two, are busy; each alone is read by its own.
#[test]
fn a_reading_with_one_active_attempt_of_several_is_busy() {
    let clocks = Clocks {
        readings: [paired(0, 0), paired(60_000_000, 60_000_000)],
        bound: [0, 0],
    };
    let bursts = [Burst {
        on: 10_000,
        off: 60_000,
    }];
    let gain = Gain {
        stage: Stage::Baseband,
        bank: Bank::Shared,
        index: 7,
    };
    let attempt = |end: u64, activity: u32| Timed {
        pass: 0,
        gain,
        attempt: Attempt {
            i: 0,
            q: 0,
            power: 50,
        },
        activity,
        cycles: 9_120,
        samples: 20,
        end,
        ended: Some(Ended::Exhausted),
    };
    let attempts = [attempt(30_000, 0), attempt(30_050, 9)];
    let scale = Scale {
        clocks,
        bursts: &bursts,
        shift: 0,
        margin: 1_000,
    };
    let two = readings(&scale, &attempts, gain, 2);
    assert_eq!((two.first.burst, two.first.burst_busy), (1, 1));
    assert_eq!((two.runs.burst, two.runs.burst_busy), (1, 1));
    let one = readings(&scale, &attempts, gain, 1);
    assert_eq!((one.first.burst, one.first.burst_busy), (1, 0));
    assert_eq!((one.runs.burst, one.runs.burst_busy), (2, 1));
}
