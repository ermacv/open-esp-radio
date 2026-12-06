//! The resources of one image analysis: the work units it may charge.
//! Running out fails the analysis with `ResourceLimited` instead of running
//! on. The work budget does not depend on the machine's load. The interrupt
//! check reads its image facts within the same limit.
use oer_tools_analysis_riscv_model::{Error, ErrorCode, Result, RunControl, RunPosition};

pub const LIMITS: oer_tools_analysis_riscv_model::OperationLimits =
    oer_tools_analysis_riscv_model::AnalysisProfile::ImageChecks.limits();

pub fn resources(
    work_units: u64,
    limited: oer_tools_analysis_riscv_model::AnalysisLimited,
) -> oer_tools_analysis_riscv_model::AnalysisResources {
    oer_tools_analysis_riscv_model::AnalysisResources::new(
        oer_tools_analysis_riscv_model::AnalysisProfile::ImageChecks,
        LIMITS,
        oer_tools_analysis_riscv_model::AnalysisUsage { work_units },
        limited,
    )
}

pub fn header(resources: &oer_tools_analysis_riscv_model::AnalysisResources) -> String {
    format!(
        "analysis_resources: {}\n",
        serde_json::to_string(resources).expect("resource provenance is JSON")
    )
}

/// The work units of one image analysis.
pub struct Budget {
    units: u64,
    limit: u64,
    position: RunPosition,
}

impl Budget {
    /// A budget of `units`.
    pub fn new(units: u64) -> Self {
        Self {
            units: 0,
            limit: units,
            position: RunPosition::default(),
        }
    }

    /// The budget of one image analysis ([`LIMITS`]).
    pub fn of_image() -> Self {
        Self::new(LIMITS.work_units)
    }

    /// The work units charged so far.
    pub fn used(&self) -> u64 {
        self.units
    }
}

impl RunControl for Budget {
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
                format!("the image analysis exceeds its {} work units", self.limit),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spent_work_units_are_resource_limited() {
        let mut budget = Budget::new(2);
        budget.checkpoint(2).unwrap();
        let error = budget.checkpoint(1).unwrap_err();
        assert_eq!(error.code, ErrorCode::ResourceLimited);
        assert_eq!(budget.used(), 3);
    }
}
