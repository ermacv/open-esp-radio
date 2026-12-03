//! A board's health at a glance, as the stand reports it: whether it is
//! attached, out of service or quarantined, and how often the stand had to
//! recover it within the last hour (`oer_tools_lab_arbiter::health`
//! derives it from the stand's own records).

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HealthState {
    /// Attached, in service, and not recovered recently.
    Ok,
    /// In service, but the stand recovered it within the window.
    RecoveredRecently,
    /// Reserved for one owner.
    Maintenance,
    /// No driver brought it to an end state: unavailable until a person
    /// returns it.
    Quarantined,
    /// Registered or journaled, but not attached now.
    NotAttached,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Health {
    pub state: HealthState,
    /// Automatic recoveries within the window, and how many of them were
    /// hardware-level.
    pub recoveries: usize,
    pub hardware_recoveries: usize,
    /// When the stand last recovered the board.
    pub last_recovery_unix: Option<u64>,
}

impl std::fmt::Display for Health {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match self.state {
            HealthState::Ok => "ok",
            HealthState::RecoveredRecently => "recovered recently",
            HealthState::Maintenance => "maintenance",
            HealthState::Quarantined => "QUARANTINED",
            HealthState::NotAttached => "not attached",
        };
        formatter.write_str(state)?;
        if self.recoveries > 0 {
            write!(
                formatter,
                " ({} recoveries, {} hardware, in the last hour)",
                self.recoveries, self.hardware_recoveries
            )?;
        }
        Ok(())
    }
}
