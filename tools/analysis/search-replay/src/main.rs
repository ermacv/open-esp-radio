//! `search-replay synthetic`: every search over synthetic curves.
//! `search-replay dense <record.json> <leak-record.json>`: the searches over a
//! dense scan's measured curves, the outer-point parabola and three models
//! against those curves, and each candidate's leakage.
//! `search-replay spacing <record.json>`: a parabola's vertex over a dense
//! scan's curves: its error by points and spacing, the fits without a
//! vertex, and the fits a far start needs.
//! `search-replay registration <record.json>`: a registration's searches
//! from their recorded start: how far it lies from the vendor's result and
//! the fits a parabola needs from there.
//! `search-replay codes <record.json>`: each scan's candidate codes, the
//! reference's and each parabola's, for the leakage left after each.
//! `search-replay board <record.json> [<conversion ns>]`: every search over
//! a board's recorded scans, after the step scan replayed in their order
//! asked every recorded point; with the cost of one conversion, each
//! search's time a pass.
//! `search-replay rx <label>=<record.json>...`: the receive DC search of
//! each record: what it is made of, each gain's line, and the candidates
//! replayed.
//! `search-replay unconverged <label>=<record.json>...`: the receive DC
//! searches that did not converge, each against its gain's converged ends;
//! a pass that lost points is read up to its last search that ends.
//! `search-replay surroundings <label>=<record.json>...`: where a pass's
//! receive search loses its attempts, what a reading of k estimates made
//! first would have said, what an early end saves, and the transmit and
//! receive parts apart (oer-notes `tasks/673`).
//! `search-replay surroundings-by-time <journals.json> <turns.json>
//! <clocks.json> <passes.json>`: a bursty sender's record read by time:
//! the common scale, each attempt on a burst or in silence, a short reading
//! at a telling gain, and what an attempt and a pass cost (`tasks/673`).
//! Each prints its table on standard output; a
//! refusal is printed there too, and the exit code is 2.

#![forbid(unsafe_code)]

use std::io::Write as _;

use oer_tools_analysis_search_replay::compare::{Curve, Start, render, row, searches};
use oer_tools_analysis_search_replay::{Reading, board, record};

/// Runs per row.
const RUNS: u32 = 400;

const USAGE: &str = "usage: search-replay synthetic | search-replay board <record.json> [<conversion ns>] | search-replay codes <record.json> | search-replay dense <record.json> <leak-record.json> | search-replay spacing <record.json> | search-replay registration <record.json> | search-replay rx <label>=<record.json>... | search-replay unconverged <label>=<record.json>... | search-replay surroundings <label>=<record.json>... | search-replay surroundings-by-time <journals.json> <turns.json> <clocks.json> <passes.json>";

fn main() -> std::process::ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let table = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["synthetic"] => Ok(synthetic()),
        ["board", path] => recorded(path, None),
        ["codes", path] => candidate_codes(path),
        ["dense", points, leaks] => dense_scan(points, leaks),
        ["spacing", points] => spacing(points),
        ["registration", points] => registration(points),
        ["rx", ref records @ ..] if !records.is_empty() => rx(records),
        ["unconverged", ref records @ ..] if !records.is_empty() => unconverged(records),
        ["surroundings", ref records @ ..] if !records.is_empty() => surroundings(records),
        ["surroundings-by-time", journals, turns, clocks, passes] => {
            by_time(journals, turns, clocks, passes)
        }
        ["board", path, nanos] => match nanos.parse() {
            Ok(nanos) => recorded(path, Some(nanos)),
            Err(error) => Err(format!("{nanos}: {error}")),
        },
        _ => Err(USAGE.to_owned()),
    };
    let (text, code) = match table {
        Ok(table) => (table, 0),
        Err(error) => (format!("search-replay: {error}\n"), 2),
    };
    match std::io::stdout().lock().write_all(text.as_bytes()) {
        Ok(()) => std::process::ExitCode::from(code),
        Err(_) => std::process::ExitCode::from(2),
    }
}

fn synthetic() -> String {
    let mut rows = Vec::new();
    for least in [[256, 256], [240, 275]] {
        for rise in [2, 4, 8] {
            for noise in [0, 3, 6, 12].map(Reading::new) {
                let curve = Curve { least, rise, noise };
                for start in [Start::Cold, Start::Warm { drift: 3 }] {
                    for search in searches(start) {
                        rows.push(row(curve, search, start, RUNS));
                    }
                }
            }
        }
    }
    render(&rows)
}

/// The dense scan's record `points` and its leakage record `leaks`: the
/// searches over the measured curves, then the dense tables.
fn dense_scan(points: &str, leaks: &str) -> Result<String, String> {
    let read = |path: &str| std::fs::read(path).map_err(|error| format!("{path}: {error}"));
    let bytes = read(points)?;
    let scans = record::scans(&bytes).map_err(|refusal| format!("{points}: {refusal:?}"))?;
    let rows = oer_tools_analysis_search_replay::dense::rows(&bytes)
        .map_err(|refusal| format!("{points}: {refusal:?}"))?;
    let leak_rows = oer_tools_analysis_search_replay::dense::rows(&read(leaks)?)
        .map_err(|refusal| format!("{leaks}: {refusal:?}"))?;
    let compared = board::compare(&scans, &rows, RUNS)
        .map_err(|mismatch| format!("{points}: the reference does not replay: {mismatch:?}"))?;
    Ok(format!(
        "{}\n{}",
        board::render(&compared, None),
        oer_tools_analysis_search_replay::dense::report(&scans, &rows, &leak_rows)
    ))
}

/// How a parabola's vertex behaves over the dense scan's record `points`.
fn spacing(points: &str) -> Result<String, String> {
    let bytes = std::fs::read(points).map_err(|error| format!("{points}: {error}"))?;
    let scans = record::scans(&bytes).map_err(|refusal| format!("{points}: {refusal:?}"))?;
    let rows = oer_tools_analysis_search_replay::dense::rows(&bytes)
        .map_err(|refusal| format!("{points}: {refusal:?}"))?;
    let noise = oer_tools_analysis_search_replay::replay::noise(&scans).unwrap_or(Reading::new(0));
    let curves = oer_tools_analysis_search_replay::spacing::measured(&scans, &rows);
    Ok(oer_tools_analysis_search_replay::spacing::report(
        &curves, noise, 200,
    ))
}

/// A registration's record `points`: the far start from its recorded
/// starts.
fn registration(points: &str) -> Result<String, String> {
    let bytes = std::fs::read(points).map_err(|error| format!("{points}: {error}"))?;
    let scans = record::scans(&bytes).map_err(|refusal| format!("{points}: {refusal:?}"))?;
    let noise = oer_tools_analysis_search_replay::replay::noise(&scans).unwrap_or(Reading::new(0));
    let (curves, left) = oer_tools_analysis_search_replay::spacing::registration(&scans);
    Ok(oer_tools_analysis_search_replay::spacing::registration_report(&curves, left, noise, 200))
}

/// The candidate codes of the record at `path`.
fn candidate_codes(path: &str) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
    let scans = record::scans(&bytes).map_err(|refusal| format!("{path}: {refusal:?}"))?;
    let codes = board::codes(&scans)
        .map_err(|mismatch| format!("{path}: the reference does not replay: {mismatch:?}"))?;
    Ok(board::render_codes(&codes))
}

/// Each record, `<label>=<path>`, read and reported.
fn rx(records: &[&str]) -> Result<String, String> {
    let mut out = String::new();
    for record in records {
        let (label, path) = record
            .split_once('=')
            .ok_or_else(|| format!("{record}: not <label>=<record.json>"))?;
        let bytes = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
        let searches = oer_tools_analysis_search_replay::rx::searches(&bytes)
            .map_err(|refusal| format!("{path}: {refusal:?}"))?;
        out.push_str(&oer_tools_analysis_search_replay::rx::report::report(
            label, &searches,
        ));
        out.push('\n');
    }
    Ok(out)
}

/// Each record, `<label>=<path>`, read keeping a pass that lost points up
/// to its last ended search, and its unconverged searches reported.
fn unconverged(records: &[&str]) -> Result<String, String> {
    use oer_tools_analysis_search_replay::rx;
    let mut read = Vec::new();
    for record in records {
        let (label, path) = record
            .split_once('=')
            .ok_or_else(|| format!("{record}: not <label>=<record.json>"))?;
        let bytes = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
        let (searches, cut) = rx::read(&bytes, rx::Drops::KeepEnded)
            .map_err(|refusal| format!("{path}: {refusal:?}"))?;
        read.push((label, searches, cut));
    }
    let records: Vec<rx::unconverged::Record<'_>> = read
        .iter()
        .map(|(label, searches, cut)| rx::unconverged::Record {
            label,
            searches,
            cut: *cut,
        })
        .collect();
    Ok(rx::unconverged::report(&records))
}

/// Each record, `<label>=<path>`, read keeping a pass that lost points up
/// to its last ended search, and its surroundings reported.
fn surroundings(records: &[&str]) -> Result<String, String> {
    use oer_tools_analysis_search_replay::rx;
    let mut read = Vec::new();
    for record in records {
        let (label, path) = record
            .split_once('=')
            .ok_or_else(|| format!("{record}: not <label>=<record.json>"))?;
        let bytes = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
        let (searches, _) = rx::read(&bytes, rx::Drops::KeepEnded)
            .map_err(|refusal| format!("{path}: {refusal:?}"))?;
        let transmit =
            rx::surroundings::transmit(&bytes).map_err(|refusal| format!("{path}: {refusal:?}"))?;
        read.push((label, searches, transmit));
    }
    let records: Vec<rx::surroundings::Record<'_>> = read
        .iter()
        .map(|(label, searches, transmit)| rx::surroundings::Record {
            label,
            searches,
            transmit,
        })
        .collect();
    Ok(rx::surroundings::report(&records))
}

/// The bursty record's four files read, and read by time.
fn by_time(journals: &str, turns: &str, clocks: &str, passes: &str) -> Result<String, String> {
    use oer_tools_analysis_search_replay::rx::timed;
    let read = |path: &str| std::fs::read(path).map_err(|error| format!("{path}: {error}"));
    fn refused(path: &str) -> impl Fn(timed::Refusal) -> String + '_ {
        move |refusal| format!("{path}: {refusal:?}")
    }
    let clock = timed::clocks(&read(clocks)?).map_err(refused(clocks))?;
    let near = clock.near();
    let attempts =
        timed::attempts(&read(journals)?, near.receiver.as_micros()).map_err(refused(journals))?;
    let bursts = timed::bursts(&read(turns)?, near.sender.as_micros()).map_err(refused(turns))?;
    let cycles = timed::pass_cycles(&read(passes)?).map_err(refused(passes))?;
    Ok(timed::report(&clock, &bursts, &attempts, &cycles))
}

/// The thin line to the file system: the record's bytes.
fn recorded(path: &str, conversion_nanos: Option<u64>) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
    let scans = record::scans(&bytes).map_err(|refusal| format!("{path}: {refusal:?}"))?;
    let compared = board::compare(&scans, &[], RUNS)
        .map_err(|mismatch| format!("{path}: the reference does not replay: {mismatch:?}"))?;
    Ok(board::render(&compared, conversion_nanos))
}
