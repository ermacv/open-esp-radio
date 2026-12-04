//! The executables an operation is given, named by their content, and the
//! work-unit and deadline control of one operation inside the calling
//! process. No project, content store or journal participates.
use crate::*;
use std::sync::Arc;

/// A static ELF executable with the content identity requests name it by,
/// computed once when the executable is made.
#[derive(Clone, Debug)]
pub struct Executable {
    bytes: Arc<[u8]>,
    id: ArtifactId,
}
impl Executable {
    pub fn new(bytes: impl Into<Arc<[u8]>>) -> Self {
        let bytes = bytes.into();
        Self {
            id: ArtifactId::of_bytes(&bytes),
            bytes,
        }
    }
    pub fn id(&self) -> &ArtifactId {
        &self.id
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Checkpoints between wall-clock deadline checks: rare enough to stay off
/// the analysis' cost, frequent enough to notice the deadline within
/// seconds.
const DEADLINE_INTERVAL: u32 = 256;

/// Work-unit and wall-clock limits of one in-process operation, and the
/// position it reached, which a working-memory failure reports.
pub struct Limits {
    units: u64,
    limit: u64,
    deadline: std::time::Instant,
    checks: u32,
    position: RunPosition,
}
impl Limits {
    pub fn used(&self) -> u64 {
        self.units
    }

    /// Limits of `max_work_units` and a wall-clock `deadline`, which the
    /// caller makes from its timeout with `Instant::checked_add`, where a
    /// timeout the clock cannot represent is refused.
    pub fn new(max_work_units: u64, deadline: std::time::Instant) -> Self {
        Self {
            units: 0,
            limit: max_work_units,
            deadline,
            checks: 0,
            position: RunPosition::default(),
        }
    }
}
impl RunControl for Limits {
    fn position(&self) -> RunPosition {
        self.position
    }
    fn set_position(&mut self, position: RunPosition) {
        self.position = position;
    }
    fn checkpoint(&mut self, units: u64) -> Result<()> {
        self.units = self.units.saturating_add(units);
        if self.units > self.limit {
            return Err(Error::new(
                ErrorCode::ResourceLimited,
                "work budget exhausted",
            ));
        }
        self.checks += 1;
        if self.checks == DEADLINE_INTERVAL {
            self.checks = 0;
            if std::time::Instant::now() > self.deadline {
                return Err(Error::new(ErrorCode::TimedOut, "deadline exceeded"));
            }
        }
        Ok(())
    }
}

/// The executable among `executables` whose content is `id`.
pub(crate) fn find<'e>(executables: &'e [Executable], id: &ArtifactId) -> Result<&'e Executable> {
    executables.iter().find(|e| e.id == *id).ok_or_else(|| {
        Error::new(
            ErrorCode::InvalidRequest,
            "the request names an executable that was not given",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_passed_deadline_is_timed_out_and_a_spent_budget_resource_limited() {
        let passed = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(1))
            .expect("a second of uptime");
        let mut limits = Limits::new(u64::MAX, passed);
        let error = (0..DEADLINE_INTERVAL)
            .find_map(|_| limits.checkpoint(1).err())
            .expect("the deadline is checked within its interval");
        assert_eq!(error.code, ErrorCode::TimedOut);
        let mut limits = Limits::new(
            1,
            std::time::Instant::now() + std::time::Duration::from_secs(60),
        );
        limits.checkpoint(1).expect("within the budget");
        assert_eq!(
            limits.checkpoint(1).map_err(|error| error.code),
            Err(ErrorCode::ResourceLimited)
        );
    }
}
