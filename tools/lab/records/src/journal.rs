//! The board journal's records (`board.jsonl` in the stand's state
//! directory, written by `oer_tools_lab_arbiter::journal::Journal`): what
//! each board of the stand carries and what happened to it — flashed
//! firmware, the host-owned startup artifact (which carries the PHY
//! calibration cache), recoveries, quarantine releases and reset soaks —
//! and the router's airtime changes. Boards are named by their MAC.
#![forbid(unsafe_code)]

use oer_tools_lab_model::rom::{RecoveryStep, ResetPath};
use serde::{Deserialize, Serialize};

/// Why a quarantined board may return: what a person did to it, or that
/// nobody needed to.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Confirmation {
    Reset,
    PowerCycle,
    /// Nobody touched it: its ROM answers the stand's own reset, so it was
    /// never beyond a script's reach, and a quarantine an older runner set
    /// on such a board is lifted in software.
    RomAnswers,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BoardEvent {
    pub unix: u64,
    pub owner: String,
    /// Repository checkout of the recording process.
    pub checkout: Option<String>,
    /// MAC of the board (its USB serial number); unknown in older records.
    #[serde(default)]
    pub device: Option<String>,
    #[serde(flatten)]
    pub kind: BoardEventKind,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum BoardEventKind {
    Flashed {
        /// HIL image class or standalone example name.
        image: String,
        application_sha256: String,
        commit: Option<String>,
        dirty: Option<bool>,
        /// Run identity or command that flashed.
        origin: String,
    },
    StartupArtifactUploaded {
        path: String,
        sha256: String,
    },
    StartupArtifactWritten {
        path: String,
        sha256: String,
        disposition: String,
    },
    /// The stand recovered an unreachable board automatically.
    Recovered {
        /// The recovery step that brought it back.
        step: RecoveryStep,
        /// Whether the failure was below the firmware: the port vanished, the
        /// ROM waited for a download, or nothing answered at all.
        hardware: bool,
        /// The ROM's reset line after the step.
        reset_line: Option<String>,
        /// The run or command that recovered it.
        origin: String,
    },
    /// A person returned a quarantined board after a reset or power cycle.
    QuarantineReleased {
        confirmation: Confirmation,
        /// What the board answered to the release check.
        check: String,
    },
    /// A reset soak: `cycles` rounds of a reset through each of `paths`,
    /// ending at the first reset after which the board did not boot.
    Soaked {
        paths: Vec<ResetPath>,
        cycles: u32,
        resets: u32,
        /// The reset that failed and what the console showed; `None` when
        /// every reset booted.
        failure: Option<String>,
    },
    /// A change of the lab router's airtime queue limits (mac80211's AQL),
    /// journaled at each phase: `intended` before anything is written,
    /// then `confirmed` (read back as written) or `unconfirmed` (the write
    /// or its read-back failed, with `reason`). `restored` marks the
    /// router's end state returning mac80211's defaults, not a lease's set;
    /// `station` that a station's own limits were written too. It names no
    /// board.
    RouterAirtimeLimit {
        phase: AirtimePhase,
        changes: Vec<AirtimeChange>,
        station: bool,
        restored: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

/// How far a journaled airtime change got.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AirtimePhase {
    Intended,
    Confirmed,
    Unconfirmed,
}

/// One access category (`vo`, `vi`, `be` or `bk`) of the router's radio,
/// its `[low, high]` limits in microseconds before and after.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AirtimeChange {
    pub ac: String,
    pub before: [u32; 2],
    pub after: [u32; 2],
}

impl std::fmt::Display for BoardEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let who = match &self.checkout {
            Some(checkout) => format!("{} ({checkout})", self.owner),
            None => self.owner.clone(),
        };
        match &self.kind {
            BoardEventKind::Flashed {
                image,
                application_sha256,
                commit,
                dirty,
                origin,
            } => {
                let commit = commit.as_deref().map_or_else(
                    || String::from("unknown commit"),
                    |commit| commit.chars().take(12).collect(),
                );
                let dirty = if *dirty == Some(true) { "+dirty" } else { "" };
                write!(
                    f,
                    "{who} flashed {image} {commit}{dirty} app {} ({origin})",
                    short_hash(application_sha256)
                )
            }
            BoardEventKind::StartupArtifactUploaded { path, sha256 } => write!(
                f,
                "{who} uploaded startup artifact {} from {path}",
                short_hash(sha256)
            ),
            BoardEventKind::StartupArtifactWritten {
                path,
                sha256,
                disposition,
            } => write!(
                f,
                "{who} wrote startup artifact {} ({disposition}) to {path}",
                short_hash(sha256)
            ),
            BoardEventKind::Recovered {
                step,
                hardware,
                reset_line,
                origin,
            } => write!(
                f,
                "{who} recovered it by {} ({} failure) in {origin}: {}",
                step_name(*step),
                if *hardware { "hardware" } else { "firmware" },
                reset_line.as_deref().unwrap_or("no reset line")
            ),
            BoardEventKind::QuarantineReleased {
                confirmation,
                check,
            } => write!(
                f,
                "{who} returned it after a {}: {check}",
                confirmation.name()
            ),
            BoardEventKind::Soaked {
                paths,
                cycles,
                resets,
                failure,
            } => write!(
                f,
                "{who} soaked it with {resets} resets in {cycles} cycles via [{}]: {}",
                paths
                    .iter()
                    .map(|path| path_name(*path))
                    .collect::<Vec<_>>()
                    .join(", "),
                failure.as_deref().unwrap_or("every reset booted")
            ),
            BoardEventKind::RouterAirtimeLimit {
                phase,
                changes,
                station,
                restored,
                reason,
            } => {
                let changes = changes
                    .iter()
                    .map(|change| {
                        format!(
                            "{} {}/{} -> {}/{} us",
                            change.ac,
                            change.before[0],
                            change.before[1],
                            change.after[0],
                            change.after[1]
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(
                    f,
                    "{who} {} the router's airtime limits ({changes}{}): {}{}",
                    if *restored { "restoring" } else { "setting" },
                    if *station {
                        ", the station's own too"
                    } else {
                        ""
                    },
                    phase.name(),
                    reason
                        .as_deref()
                        .map(|why| format!(", {why}"))
                        .unwrap_or_default()
                )
            }
        }
    }
}

impl Confirmation {
    /// The confirmation's name in an event's text.
    fn name(self) -> &'static str {
        match self {
            Self::Reset => "Reset",
            Self::PowerCycle => "PowerCycle",
            Self::RomAnswers => "RomAnswers",
        }
    }
}

impl AirtimePhase {
    /// The phase's name in an event's text.
    fn name(self) -> &'static str {
        match self {
            Self::Intended => "Intended",
            Self::Confirmed => "Confirmed",
            Self::Unconfirmed => "Unconfirmed",
        }
    }
}

/// A recovery step's name in an event's text.
fn step_name(step: RecoveryStep) -> &'static str {
    match step {
        RecoveryStep::RtsReset => "RtsReset",
        RecoveryStep::PowerCycle => "PowerCycle",
        RecoveryStep::PowerOn => "PowerOn",
        RecoveryStep::JtagReset => "JtagReset",
        RecoveryStep::DownloadEntry => "DownloadEntry",
        RecoveryStep::Reflash => "Reflash",
    }
}

/// A reset path's name in an event's text.
fn path_name(path: ResetPath) -> &'static str {
    match path {
        ResetPath::Rts => "Rts",
        ResetPath::Jtag => "Jtag",
        ResetPath::Power => "Power",
        ResetPath::Download => "Download",
    }
}

fn short_hash(hash: &str) -> &str {
    hash.get(..12).unwrap_or(hash)
}

impl BoardEvent {
    /// The startup-artifact host file the event names, if any.
    pub fn artifact_path(&self) -> Option<&str> {
        match &self.kind {
            BoardEventKind::StartupArtifactUploaded { path, .. }
            | BoardEventKind::StartupArtifactWritten { path, .. } => Some(path),
            BoardEventKind::Flashed { .. }
            | BoardEventKind::Recovered { .. }
            | BoardEventKind::QuarantineReleased { .. }
            | BoardEventKind::Soaked { .. }
            | BoardEventKind::RouterAirtimeLimit { .. } => None,
        }
    }
}

/// What an image written into a board is: the name the journal knows it
/// by (a HIL image class, a catalog image, an example), the SHA-256 of its
/// application, the source it was built from and who wrote it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ImageIdentity {
    pub name: String,
    pub sha256: String,
    pub commit: Option<String>,
    pub dirty: Option<bool>,
    /// The run or command that wrote it.
    pub origin: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_s_text_names_its_step_confirmation_paths_and_phase_as_their_variants() {
        for step in [
            RecoveryStep::RtsReset,
            RecoveryStep::PowerCycle,
            RecoveryStep::PowerOn,
            RecoveryStep::JtagReset,
            RecoveryStep::DownloadEntry,
            RecoveryStep::Reflash,
        ] {
            assert_eq!(step_name(step), format!("{step:?}"));
        }
        for confirmation in [
            Confirmation::Reset,
            Confirmation::PowerCycle,
            Confirmation::RomAnswers,
        ] {
            assert_eq!(confirmation.name(), format!("{confirmation:?}"));
        }
        for phase in [
            AirtimePhase::Intended,
            AirtimePhase::Confirmed,
            AirtimePhase::Unconfirmed,
        ] {
            assert_eq!(phase.name(), format!("{phase:?}"));
        }
        let paths = [
            ResetPath::Rts,
            ResetPath::Jtag,
            ResetPath::Power,
            ResetPath::Download,
        ];
        let event = |kind| BoardEvent {
            unix: 5,
            owner: "lab".to_owned(),
            checkout: None,
            device: None,
            kind,
        };
        for paths in [&paths[..], &[]] {
            let soaked = event(BoardEventKind::Soaked {
                paths: paths.to_vec(),
                cycles: 1,
                resets: 2,
                failure: None,
            });
            assert_eq!(
                soaked.to_string(),
                format!(
                    "lab soaked it with 2 resets in 1 cycles via {paths:?}: every reset booted"
                )
            );
        }
        let recovered = event(BoardEventKind::Recovered {
            step: RecoveryStep::JtagReset,
            hardware: false,
            reset_line: None,
            origin: "run".to_owned(),
        });
        assert_eq!(
            recovered.to_string(),
            "lab recovered it by JtagReset (firmware failure) in run: no reset line"
        );
        let released = event(BoardEventKind::QuarantineReleased {
            confirmation: Confirmation::RomAnswers,
            check: "boots".to_owned(),
        });
        assert_eq!(
            released.to_string(),
            "lab returned it after a RomAnswers: boots"
        );
    }
}
