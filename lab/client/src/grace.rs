//! How long a tool of the stand has to end: the rungs of the ladder
//! ([`oer_host_os_process::grace`]) that a session on the stand needs.
//!
//! The tools that nest, each with the grace it gives the next
//! (`host-os/process/README.md` says what outlives a kill):
//!
//! | A | B (A's grace for it) | B's children (their grace) |
//! |---|---|---|
//! | `cargo stand lease -- …` | the lease's command, e.g. `cargo hil run` ([`RUNS_A_SESSION_ENDER`], 65 s) | `cargo hil`'s Cargo and scenario ([`ENDS_A_SESSION`], 60 s) |
//! | `cargo hil run` | Cargo running the scenario's harness, one group ([`ENDS_A_SESSION`], 60 s) | the harness's own children: image builds' Cargo, `git` (`NOTHING_TO_RELEASE`, 1 s) |
//! | `cargo stand lease -- cargo fw …` | Cargo running the image pipeline, one group ([`RUNS_A_SESSION_ENDER`], 65 s) | the pipeline's Cargo builds (`NOTHING_TO_RELEASE`, 1 s), their compilers and build scripts in each build's group |
//!
//! On a terminal `cargo stand lease` runs its command as a
//! `foreground::Child`, with the same grace.

use std::time::Duration;

use oer_host_os_process::grace::{Grace, RELEASES_ON_SIGTERM};

/// A tool that ends a session on the stand: its operations, the board's
/// state and its lease (a scenario's host program).
pub const ENDS_A_SESSION: Grace = RELEASES_ON_SIGTERM.above(Duration::from_secs(55));

/// A tool that runs a tool which ends a session on the stand (the command
/// of a lease).
pub const RUNS_A_SESSION_ENDER: Grace = ENDS_A_SESSION.above(Duration::from_secs(5));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_runs_a_session_s_ender_waits_longer_than_it() {
        let rungs = [RELEASES_ON_SIGTERM, ENDS_A_SESSION, RUNS_A_SESSION_ENDER]
            .map(|rung| rung.duration().as_secs());
        assert_eq!(rungs, [5, 60, 65]);
    }
}
