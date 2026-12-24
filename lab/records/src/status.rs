//! A snapshot of the stand for `cargo stand queue`: who holds and who waits,
//! the owners' balances, the boards with their firmware and health, and
//! the recent leases (`oer_lab_arbiter::Arbiter::status` takes it).

use std::{
    fmt::Write as _,
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};

use crate::claims::Claim;
use crate::history::LeaseRecord;
use crate::journal::BoardEvent;
use crate::readiness::Readiness;
use crate::{moments, spans, standing::Standing};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Status {
    /// Leases held now; leases on disjoint resources run in parallel.
    pub holders: Vec<HolderStatus>,
    /// In service order: by owner balance, then arrival.
    pub queue: Vec<QueuedStatus>,
    /// Every recently active owner's balance, highest first.
    pub balances: Vec<BalanceStatus>,
    /// Registered, attached or journaled boards.
    pub devices: Vec<DeviceStatus>,
    /// The newest event of every startup-artifact host file.
    pub startup_artifacts: Vec<BoardEvent>,
    pub recent: Vec<LeaseRecord>,
    /// Boards out of service.
    #[serde(default)]
    pub maintenance: Vec<crate::maintenance::Maintenance>,
    /// Every stateful resource's readiness.
    #[serde(default)]
    pub resources: Vec<(String, Readiness)>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DeviceStatus {
    /// `None` for journal records that predate device identities.
    pub mac: Option<String>,
    pub label: String,
    /// The port it is attached at now.
    pub port: Option<String>,
    pub firmware: Option<BoardEvent>,
    /// `None` for journal records without a device identity.
    pub health: Option<crate::health::Health>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct HolderStatus {
    pub id: u64,
    pub owner: String,
    pub work: String,
    pub pid: u32,
    #[serde(rename = "elapsed_secs", with = "spans::seconds")]
    pub elapsed: Duration,
    /// Expected duration from earlier leases; never a limit.
    #[serde(rename = "estimate_secs", with = "spans::seconds")]
    pub estimate: Duration,
    #[serde(rename = "balance_ms")]
    pub balance: Standing,
    pub claims: String,
    /// The HIL run the lease executes, when a runner requested it.
    pub run: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BalanceStatus {
    pub owner: String,
    #[serde(rename = "balance_ms")]
    pub balance: Standing,
    pub holding: bool,
    pub waiting: bool,
    #[serde(rename = "last_active_unix_ms", with = "moments::millis")]
    pub last_active: SystemTime,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct QueuedStatus {
    pub id: u64,
    pub owner: String,
    pub work: String,
    pub pid: u32,
    #[serde(rename = "waiting_secs", with = "spans::seconds")]
    pub waiting: Duration,
    #[serde(rename = "estimate_secs", with = "spans::seconds")]
    pub estimate: Duration,
    #[serde(rename = "balance_ms")]
    pub balance: Standing,
    /// Conflicting waiting requests served before this one.
    pub ahead: usize,
    #[serde(rename = "expected_start_secs", with = "spans::seconds")]
    pub expected_start: Duration,
    pub claims: String,
    /// The unavailable resources it waits for: no time tells its start
    /// while one stays. Each with why.
    #[serde(default)]
    pub blocked_by: Vec<String>,
}

impl QueuedStatus {
    /// When it starts, as far as the stand can tell.
    fn start(&self) -> String {
        if self.blocked_by.is_empty() {
            format!("start in ~{}", format_duration(self.expected_start))
        } else {
            format!(
                "waits for {}: `cargo stand devices release` returns it",
                self.blocked_by.join(", ")
            )
        }
    }
}

/// `45s`, `12m30s`, `1h05m`.
pub fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match (seconds / 3600, seconds % 3600 / 60, seconds % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, 0) => format!("{m}m"),
        (0, m, s) => format!("{m}m{s:02}s"),
        (h, m, _) => format!("{h}h{m:02}m"),
    }
}

/// `board:AA, air (shared)` or `the whole stand`.
pub fn describe_claims(claims: &[Claim]) -> String {
    if claims
        .iter()
        .any(|claim| claim.resource == crate::claims::STAND)
    {
        return String::from("the whole stand");
    }
    claims
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// A holder's estimate, and how far it has run past it.
fn estimate(elapsed: Duration, estimate: Duration) -> String {
    let estimated = format_duration(estimate);
    match elapsed.checked_sub(estimate) {
        Some(overdue) if overdue.as_secs() > 0 => format!(
            "estimated {estimated}, overdue by {}",
            format_duration(overdue)
        ),
        _ => format!("estimated {estimated}"),
    }
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut text = String::new();
        if self.holders.is_empty() {
            writeln!(text, "held:    free")?;
        }
        for holder in &self.holders {
            writeln!(
                text,
                "held:    #{} {} `{}` on {} pid {}, {} ({}), balance {}",
                holder.id,
                holder.owner,
                holder.work,
                holder.claims,
                holder.pid,
                format_duration(holder.elapsed),
                estimate(holder.elapsed, holder.estimate),
                holder.balance
            )?;
        }
        if self.queue.is_empty() {
            writeln!(text, "queue:   empty")?;
        }
        for (position, entry) in self.queue.iter().enumerate() {
            writeln!(
                text,
                "queue {}: #{} {} `{}` on {} pid {}, balance {}, behind {}, waiting {}, \
                 estimated {}, {}",
                position.saturating_add(1),
                entry.id,
                entry.owner,
                entry.work,
                entry.claims,
                entry.pid,
                entry.balance,
                entry.ahead,
                format_duration(entry.waiting),
                format_duration(entry.estimate),
                entry.start()
            )?;
        }
        if let Some(next) = self.queue.first() {
            writeln!(
                text,
                "next:    {} (balance {}) is served first among conflicting requests; the \
                 highest balance goes first",
                next.owner, next.balance
            )?;
        }
        if !self.balances.is_empty() {
            writeln!(
                text,
                "balances (held time is charged, blocked waiting is credited, halving every 2h):"
            )?;
        }
        for balance in &self.balances {
            writeln!(
                text,
                "  {:>8} {}{}",
                balance.balance,
                balance.owner,
                match (balance.holding, balance.waiting) {
                    (true, true) => " (holding, waiting)",
                    (true, false) => " (holding)",
                    (false, true) => " (waiting)",
                    (false, false) => "",
                }
            )?;
        }
        let describe = |event: &Option<BoardEvent>| {
            event
                .as_ref()
                .map_or_else(|| String::from("unknown"), ToString::to_string)
        };
        if self.devices.is_empty() {
            writeln!(text, "boards:  none known")?;
        }
        for device in &self.devices {
            writeln!(
                text,
                "board {} [{}]{}: {}",
                device.label,
                device.port.as_deref().unwrap_or("not attached"),
                device
                    .health
                    .as_ref()
                    .map(|health| format!(" (health: {health})"))
                    .unwrap_or_default(),
                describe(&device.firmware)
            )?;
        }
        for board in &self.maintenance {
            writeln!(
                text,
                "MAINTENANCE {} by {}: {}",
                board.mac, board.owner, board.reason
            )?;
        }
        for artifact in &self.startup_artifacts {
            writeln!(text, "startup artifact (host file): {artifact}")?;
        }
        if !self.recent.is_empty() {
            writeln!(text, "recent leases:")?;
        }
        for record in &self.recent {
            writeln!(
                text,
                "  #{} {} `{}` {} {}, balance after {}",
                record.id,
                record.owner,
                record.work,
                format_duration(record.held()),
                record.outcome.name(),
                record.balance_after
            )?;
        }
        f.write_str(text.trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocked_request_tells_what_it_waits_for_and_no_start() {
        let mut entry = QueuedStatus {
            id: 1,
            owner: "amy".to_owned(),
            work: "hil".to_owned(),
            pid: 1,
            waiting: Duration::ZERO,
            estimate: Duration::from_secs(60),
            balance: Standing::ZERO,
            ahead: 0,
            expected_start: Duration::ZERO,
            claims: "router".to_owned(),
            blocked_by: Vec::new(),
        };
        assert_eq!(entry.start(), "start in ~0s");
        entry.blocked_by = vec!["router (its radio keeps mon0)".to_owned()];
        assert_eq!(
            entry.start(),
            "waits for router (its radio keeps mon0): `cargo stand devices release` returns it"
        );
    }

    #[test]
    fn a_duration_is_shown_by_its_two_largest_units() {
        for (seconds, text) in [
            (0, "0s"),
            (45, "45s"),
            (750, "12m30s"),
            (900, "15m"),
            (3900, "1h05m"),
        ] {
            assert_eq!(format_duration(Duration::from_secs(seconds)), text);
        }
    }

    #[test]
    fn a_holder_past_its_estimate_is_shown_overdue() {
        let after = |elapsed| estimate(Duration::from_secs(elapsed), Duration::from_secs(300));
        assert_eq!(after(60), "estimated 5m");
        assert_eq!(after(300), "estimated 5m");
        assert_eq!(after(420), "estimated 5m, overdue by 2m");
    }
}
