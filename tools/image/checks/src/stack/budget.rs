//! The resources of one image analysis: the work units it may charge.
//! Running out fails the analysis with `ResourceLimited` instead of running
//! on. The work budget does not depend on the machine's load. The interrupt
//! check reads its image facts within the same limit.
use oer_tools_analysis_riscv_model::Work;

/// The analysis's name in the report.
pub const NAME: &str = "image-checks";

/// The work one image analysis may spend: 10⁹ units, a bound on a run
/// rather than a measured need, the same for every image.
pub const LIMITS: oer_tools_analysis_riscv_model::OperationLimits =
    oer_tools_analysis_riscv_model::OperationLimits {
        work_units: 1_000_000_000,
    };

pub fn resources(
    work_units: u64,
    limited: oer_tools_analysis_riscv_model::AnalysisLimited,
) -> oer_tools_analysis_riscv_model::AnalysisResources {
    oer_tools_analysis_riscv_model::AnalysisResources::new(
        NAME,
        LIMITS,
        oer_tools_analysis_riscv_model::AnalysisUsage { work_units },
        limited,
    )
}

pub fn header(resources: &oer_tools_analysis_riscv_model::AnalysisResources) -> String {
    format!("analysis_resources: {}\n", resources_json(resources))
}

/// The resources of an analysis as JSON, as a report and the record show
/// them.
pub fn resources_json(resources: &oer_tools_analysis_riscv_model::AnalysisResources) -> String {
    serde_json::to_string(resources).expect("resource provenance is JSON")
}

/// The work of one image analysis, limited to [`LIMITS`].
pub fn of_image() -> Work {
    Work::new(LIMITS.work_units)
}
