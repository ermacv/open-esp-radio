//! `search-replay synthetic`: every search over synthetic curves, as a
//! table on standard output.

#![forbid(unsafe_code)]
#![expect(
    clippy::print_stderr,
    reason = "host tool: its refusal of an unknown command is a line on standard error"
)]

use std::io::Write as _;

use oer_tools_analysis_search_replay::compare::{Curve, Start, render, row, searches};

/// Runs per row.
const RUNS: u32 = 400;

fn main() -> std::process::ExitCode {
    let mut arguments = std::env::args().skip(1);
    if arguments.next().as_deref() != Some("synthetic") || arguments.next().is_some() {
        eprintln!("usage: search-replay synthetic");
        return std::process::ExitCode::FAILURE;
    }
    let mut rows = Vec::new();
    for least in [[256, 256], [240, 275]] {
        for rise in [2, 4, 8] {
            for noise in [0, 3, 6, 12] {
                let curve = Curve { least, rise, noise };
                for start in [Start::Cold, Start::Warm { drift: 3 }] {
                    for search in searches(start) {
                        rows.push(row(curve, search, start, RUNS));
                    }
                }
            }
        }
    }
    match std::io::stdout().lock().write_all(render(&rows).as_bytes()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("search-replay: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
