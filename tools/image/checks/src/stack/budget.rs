//! The resources of one image analysis: the working memory it may reserve,
//! the work units it may charge and the time it may take. Running out of
//! any fails the analysis with `ResourceLimited` instead of running on.
//!
//! Working memory is capped at 1 GiB for the full station/IP image together
//! with the pinned ROM, typed debug facts and interrupt analysis.
//! The work budget is the primary bound: it does not depend on the
//! machine's load. The deadline is a backstop. Working memory covers the
//! image's and the ROM's bytes, their facts, the value analysis, and every
//! structure of the stack analysis that grows with the image: the facts it
//! keeps of each function, the DWARF and type facts, and the resolutions
//! (`oer-tools-image-stack`). Outside it stay the caches addr2line grows for the
//! inline chains, which the working memory's contract leaves to the
//! library, and the pre-existing bound scratch and critical-path structures.
//! First-discovery predecessors are admitted by each bound's caller through
//! a ledger, alongside the image's retained facts, within these same limits.
//! The runtime and bootstrap stack reports state the original image-analysis
//! usage; the separate reachability reports include the peak with witnesses.
//! The interrupt check reads its image facts within the same limits.
use oer_portable_clock::Clock;
use oer_tools_analysis_riscv_model::{Error, ErrorCode, Result, RunControl, RunPosition};

pub const LIMITS: oer_tools_analysis_riscv_model::OperationLimits =
    oer_tools_analysis_riscv_model::AnalysisProfile::ImageChecks.limits();

pub fn resources(
    work_units: u64,
    peak_admitted_bytes: u64,
    limited: oer_tools_analysis_riscv_model::AnalysisLimited,
) -> oer_tools_analysis_riscv_model::AnalysisResources {
    oer_tools_analysis_riscv_model::AnalysisResources::new(
        oer_tools_analysis_riscv_model::AnalysisProfile::ImageChecks,
        LIMITS,
        oer_tools_analysis_riscv_model::AnalysisUsage {
            work_units,
            peak_admitted_bytes,
        },
        limited,
    )
}

pub fn header(
    resources: &oer_tools_analysis_riscv_model::AnalysisResources,
    memory_peak: u64,
) -> String {
    let mut resources = resources.clone();
    resources.usage.peak_admitted_bytes = memory_peak;
    format!(
        "analysis_resources: {}\n",
        serde_json::to_string(&resources).expect("resource provenance is JSON")
    )
}

/// Checkpoints between wall-clock checks.
const DEADLINE_INTERVAL: u32 = 256;

/// The work units and deadline of one image analysis, on the clock the
/// caller passes.
pub struct Budget<'c> {
    units: u64,
    limit: u64,
    clock: &'c dyn Clock,
    deadline: oer_portable_time::Instant,
    checks: u32,
    position: RunPosition,
}

impl<'c> Budget<'c> {
    /// A budget of `units` until `deadline` on `clock`, which the caller
    /// makes from its timeout with `Clock::deadline_after`.
    pub fn new(units: u64, clock: &'c dyn Clock, deadline: oer_portable_time::Instant) -> Self {
        Self {
            units: 0,
            limit: units,
            clock,
            deadline,
            checks: 0,
            position: RunPosition::default(),
        }
    }

    /// The budget of one image analysis ([`LIMITS`]) starting now on
    /// `clock`; a timeout the clock cannot represent is refused.
    pub fn of_image(clock: &'c dyn Clock) -> Result<Self> {
        let timeout = oer_tools_os_clock::span(std::time::Duration::from_millis(LIMITS.timeout_ms));
        let deadline = clock.deadline_after(timeout).map_err(|_| {
            Error::new(
                ErrorCode::ResourceLimited,
                "the image analysis' time limit is past the clock's end",
            )
        })?;
        Ok(Self::new(LIMITS.work_units, clock, deadline))
    }

    /// The work units charged so far.
    pub fn used(&self) -> u64 {
        self.units
    }
}

impl RunControl for Budget<'_> {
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
        self.checks += 1;
        if self.checks == DEADLINE_INTERVAL {
            self.checks = 0;
            if self.clock.now() > self.deadline {
                return Err(Error::new(
                    ErrorCode::TimedOut,
                    "the image analysis exceeds its time limit",
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_portable_time_virtual::VirtualClock;

    #[test]
    fn the_deadline_is_on_the_clock_passed_and_checked_every_interval() {
        let clock = VirtualClock::<1>::new();
        let mut budget = Budget::of_image(&clock).unwrap();
        for _ in 0..DEADLINE_INTERVAL {
            budget.checkpoint(1).unwrap();
        }
        // The time limit reached but not passed is not timed out.
        clock
            .advance(oer_tools_os_clock::span(std::time::Duration::from_millis(
                LIMITS.timeout_ms,
            )))
            .unwrap();
        for _ in 0..DEADLINE_INTERVAL {
            budget.checkpoint(1).unwrap();
        }
        clock
            .advance(oer_portable_time::Duration::from_micros(1))
            .unwrap();
        for _ in 1..DEADLINE_INTERVAL {
            budget.checkpoint(1).unwrap();
        }
        let error = budget.checkpoint(1).unwrap_err();
        assert_eq!(error.code, ErrorCode::TimedOut);
        assert_eq!(budget.used(), u64::from(DEADLINE_INTERVAL) * 3);
    }

    #[test]
    fn spent_work_units_are_resource_limited_and_a_deadline_past_the_clock_refused() {
        let clock = VirtualClock::<1>::new();
        let mut budget = Budget::new(2, &clock, clock.now());
        budget.checkpoint(2).unwrap();
        let error = budget.checkpoint(1).unwrap_err();
        assert_eq!(error.code, ErrorCode::ResourceLimited);
        let end = VirtualClock::<1>::starting_at(oer_portable_time::Instant::from_micros(u64::MAX));
        let error = Budget::of_image(&end).err().unwrap();
        assert_eq!(error.code, ErrorCode::ResourceLimited);
    }
}
