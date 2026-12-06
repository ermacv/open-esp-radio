//! The executables an operation is given, named by their content, and the
//! work-unit control of one operation inside the calling process. No project, content store or journal participates.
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

/// The work-unit limit of one in-process operation, and the position it
/// reached, which a working-memory failure reports.
pub struct Limits {
    units: u64,
    limit: u64,
    position: RunPosition,
}
impl Limits {
    pub fn used(&self) -> u64 {
        self.units
    }

    /// Limits of `max_work_units`.
    pub fn new(max_work_units: u64) -> Self {
        Self {
            units: 0,
            limit: max_work_units,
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
    fn a_spent_budget_is_resource_limited() {
        let mut limits = Limits::new(1);
        limits.checkpoint(1).expect("within the budget");
        assert_eq!(
            limits.checkpoint(1).map_err(|error| error.code),
            Err(ErrorCode::ResourceLimited)
        );
    }
}
