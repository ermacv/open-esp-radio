//! Cooperative resource ports. These contain no platform clock or process policy.
use crate::*;

mod report;
pub use report::*;

pub const DEFAULT_WORK_UNITS: u64 = 1_000_000_000;
pub const WORK_BLOCK: usize = 4096;

/// The local question whose budget ran out; never an operation failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LocalBudgetScope {
    ReadFlow,
    ArgumentSummary,
    SignatureAudit,
    FunctionExpressions,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalBudgetExceeded {
    pub limit: u64,
    pub scope: LocalBudgetScope,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunPhase {
    PrepareObject,
    PrepareSection,
    Materialize,
    AnalyzeFunction,
    AnalyzeValues,
    #[default]
    Starting,
    ReadCaptured,
    Members,
    Elf,
}

/// Physical position, not arbitrary input text. Ordinals are zero based.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunPosition {
    pub phase: RunPhase,
    pub input: Option<u64>,
    pub member: Option<u64>,
    pub table: Option<u64>,
    pub entry: Option<u64>,
    pub artifact: Option<[u8; 32]>,
}
impl RunPosition {
    pub fn artifact(&mut self, id: &ArtifactId) {
        let mut digest = [0; 32];
        hex::decode_to_slice(id.as_str(), &mut digest)
            .expect("ArtifactId validates exactly 32 hexadecimal bytes");
        self.artifact = Some(digest);
    }
}

/// The work of one operation: the units spent, its limit and the position
/// it reached, with the allowances of the functions now inside it. All costs
/// are charged before work; a zero charge is still a checkpoint. Byte work is
/// charged in bounded blocks.
pub struct Work {
    spent: u64,
    limit: u64,
    position: RunPosition,
    /// The allowances in force, the innermost last.
    allowances: Vec<Allowance>,
}

/// What a function's allowance counts ([`Work::within`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Counted {
    /// Every charge inside it.
    Charges,
    /// Only its visits ([`Work::visit`]); other charges inside it reach the
    /// operation as checkpoints of no units.
    Visits,
}

/// One function's allowance: what it has left, and the budget it names
/// when it runs out.
struct Allowance {
    remaining: u64,
    budget: LocalBudgetExceeded,
    counted: Counted,
}

impl Work {
    /// The work of an operation limited to `limit` units.
    pub fn new(limit: u64) -> Self {
        Self {
            spent: 0,
            limit,
            position: RunPosition::default(),
            allowances: Vec::new(),
        }
    }

    /// The units charged so far.
    pub fn spent(&self) -> u64 {
        self.spent
    }

    /// The operation's limit.
    pub fn limit(&self) -> u64 {
        self.limit
    }

    pub fn position(&self) -> RunPosition {
        self.position
    }

    pub fn set_position(&mut self, position: RunPosition) {
        self.position = position;
    }

    /// Enter `phase`: a checkpoint of no units.
    pub fn phase(&mut self, phase: RunPhase) -> Result<()> {
        self.position.phase = phase;
        self.checkpoint(0)
    }

    /// Charge the work of `bytes` bytes, a unit a block of [`WORK_BLOCK`].
    pub fn bytes(&mut self, bytes: usize) -> Result<()> {
        self.checkpoint(bytes.div_ceil(WORK_BLOCK) as u64)
    }

    /// Charge `units`: to every allowance that counts charges, inside out,
    /// and to the operation.
    ///
    /// # Errors
    ///
    /// `LocalBudgetExceeded` of the innermost allowance that has too little
    /// left, after a checkpoint of no units outside it; `ResourceLimited`
    /// when the operation's limit is passed.
    pub fn checkpoint(&mut self, units: u64) -> Result<()> {
        self.charge_from(self.allowances.len(), units, false)
    }

    /// Charge one visit to the innermost allowance, whatever it counts, and
    /// on outward as [`Self::checkpoint`] does.
    ///
    /// # Errors
    ///
    /// As [`Self::checkpoint`].
    pub fn visit(&mut self) -> Result<()> {
        self.charge_from(self.allowances.len(), 1, true)
    }

    /// Run `body` within an allowance of `limit` units named by `scope`,
    /// taken from this work: what is charged inside it is charged here too.
    ///
    /// # Errors
    ///
    /// `body`'s; `LocalBudgetExceeded` when the allowance runs out.
    pub fn within<T>(
        &mut self,
        limit: u64,
        scope: LocalBudgetScope,
        counted: Counted,
        body: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.allowances.push(Allowance {
            remaining: limit,
            budget: LocalBudgetExceeded { limit, scope },
            counted,
        });
        let result = body(self);
        // The allowance this call pushed; `body` returns every one it took.
        self.allowances.pop();
        result
    }

    /// Run `body` outside every allowance in force: what it charges reaches
    /// the operation alone.
    ///
    /// # Errors
    ///
    /// `body`'s.
    pub fn outside<T>(&mut self, body: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let allowances = std::mem::take(&mut self.allowances);
        let result = body(self);
        self.allowances = allowances;
        result
    }

    /// Charge `units` from the allowance below `depth`, outward. `visit`
    /// makes the first allowance count the units whatever it counts.
    fn charge_from(&mut self, depth: usize, units: u64, visit: bool) -> Result<()> {
        let mut units = units;
        let mut visit = visit;
        let mut depth = depth;
        while let Some(at) = depth.checked_sub(1) {
            let Some(allowance) = self.allowances.get_mut(at) else {
                break;
            };
            depth = at;
            if allowance.counted == Counted::Visits && !visit {
                units = 0;
                continue;
            }
            visit = false;
            match allowance.remaining.checked_sub(units) {
                Some(remaining) => allowance.remaining = remaining,
                None => {
                    let budget = allowance.budget;
                    self.charge_from(depth, 0, false)?;
                    return Err(Error::new(
                        ErrorCode::LocalBudgetExceeded(budget),
                        "a function's work allowance is exhausted",
                    ));
                }
            }
        }
        self.spent = self.spent.saturating_add(units);
        if self.spent > self.limit {
            return Err(Error::new(
                ErrorCode::ResourceLimited,
                format!("the work budget of {} units is exhausted", self.limit),
            ));
        }
        Ok(())
    }
}

/// Preserve typed errors transported through std I/O adapters.
pub fn storage_io(error: std::io::Error) -> Error {
    if let Some(typed) = error.get_ref().and_then(|e| e.downcast_ref::<Error>()) {
        return typed.clone();
    }
    let code = match error.kind() {
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => ErrorCode::DiskFull,
        _ => ErrorCode::Io,
    };
    Error::new(code, error.to_string())
}

#[cfg(test)]
mod library_tests {
    use super::*;

    #[test]
    fn local_budget_transport_keeps_scope_and_limit_without_parsing_prose() {
        for scope in [
            LocalBudgetScope::ArgumentSummary,
            LocalBudgetScope::FunctionExpressions,
        ] {
            let budget = LocalBudgetExceeded {
                limit: 100_000,
                scope,
            };
            let error = Error::new(ErrorCode::LocalBudgetExceeded(budget), "arbitrary prose");
            let bytes = serde_json::to_vec(&error).expect("serialize local error");
            let recovered: Error = serde_json::from_slice(&bytes).expect("deserialize local error");
            assert_eq!(recovered, error);
            assert_eq!(recovered.code, ErrorCode::LocalBudgetExceeded(budget));
        }
    }

    #[test]
    fn artifact_positions_keep_the_validated_digest_bytes() {
        let id: ArtifactId = format!("00{}ff", "1a".repeat(30)).parse().unwrap();
        let mut position = RunPosition::default();
        position.artifact(&id);
        let mut expected = [0x1a; 32];
        expected[0] = 0;
        expected[31] = 255;
        assert_eq!(position.artifact, Some(expected));
    }
}

#[cfg(test)]
mod work_tests {
    use super::*;

    const SCOPE: LocalBudgetScope = LocalBudgetScope::ReadFlow;

    fn local(limit: u64) -> ErrorCode {
        ErrorCode::LocalBudgetExceeded(LocalBudgetExceeded {
            limit,
            scope: SCOPE,
        })
    }

    #[test]
    fn passing_the_limit_is_resource_limited() {
        let mut work = Work::new(2);
        work.checkpoint(2).expect("at the limit");
        assert_eq!(
            work.checkpoint(1).expect_err("past the limit").code,
            ErrorCode::ResourceLimited
        );
        assert_eq!(work.spent(), 3);
        assert_eq!(work.limit(), 2);
    }

    #[test]
    fn an_allowance_charges_its_caller_and_refuses_with_its_scope() {
        let mut work = Work::new(u64::MAX);
        let error = work
            .within(2, SCOPE, Counted::Charges, |inside| {
                inside.checkpoint(1)?;
                inside.checkpoint(2)
            })
            .expect_err("the allowance runs out");
        assert_eq!(error.code, local(2));
        assert_eq!(work.spent(), 1, "a refused charge reaches no one");
        work.checkpoint(5)
            .expect("the allowance ended with its scope");
        assert_eq!(work.spent(), 6);
    }

    #[test]
    fn a_visit_allowance_counts_visits_and_passes_other_work_as_checkpoints() {
        let mut work = Work::new(u64::MAX);
        let error = work
            .within(2, SCOPE, Counted::Visits, |inside| {
                inside.checkpoint(1_000_000)?;
                inside.visit()?;
                inside.checkpoint(1_000_000)?;
                inside.visit()?;
                inside.visit()
            })
            .expect_err("the third visit");
        assert_eq!(error.code, local(2));
        assert_eq!(work.spent(), 2);
    }

    #[test]
    fn the_operation_limit_holds_inside_a_visit_allowance() {
        let mut work = Work::new(0);
        work.checkpoint(1).expect_err("the limit is passed");
        let error = work
            .within(2, SCOPE, Counted::Visits, |inside| inside.checkpoint(32))
            .expect_err("the operation is out of work");
        assert_eq!(error.code, ErrorCode::ResourceLimited);
    }

    #[test]
    fn nested_allowances_charge_outward_and_the_short_one_refuses() {
        let mut work = Work::new(u64::MAX);
        let error = work
            .within(3, SCOPE, Counted::Charges, |outer| {
                outer.within(
                    10,
                    LocalBudgetScope::ArgumentSummary,
                    Counted::Charges,
                    |inner| {
                        inner.checkpoint(2)?;
                        inner.checkpoint(2)
                    },
                )
            })
            .expect_err("the outer allowance runs out");
        assert_eq!(error.code, local(3));
        assert_eq!(work.spent(), 2);
    }

    #[test]
    fn an_outer_visit_allowance_counts_only_its_own_visits() {
        // A charge inside an allowance of charges does not reach the visits
        // around it: the outer one keeps its one visit.
        let mut work = Work::new(u64::MAX);
        let error = work
            .within(1, SCOPE, Counted::Visits, |outer| {
                outer
                    .within(
                        10,
                        LocalBudgetScope::ArgumentSummary,
                        Counted::Charges,
                        |inner| inner.checkpoint(5),
                    )
                    .expect("within the inner allowance");
                outer.visit().expect("the outer allowance keeps its visit");
                outer.visit()
            })
            .expect_err("the outer allowance's second visit");
        assert_eq!(error.code, local(1));
        // A visit inside an allowance of visits is that allowance's alone:
        // the outer one is not charged.
        let mut work = Work::new(u64::MAX);
        let error = work
            .within(1, SCOPE, Counted::Visits, |outer| {
                outer
                    .within(
                        10,
                        LocalBudgetScope::ArgumentSummary,
                        Counted::Visits,
                        |inner| inner.visit(),
                    )
                    .expect("within the inner allowance");
                outer.visit().expect("the outer allowance keeps its visit");
                outer.visit()
            })
            .expect_err("the outer allowance's second visit");
        assert_eq!(error.code, local(1));
    }

    #[test]
    fn work_outside_the_allowances_reaches_the_operation_alone() {
        let mut work = Work::new(u64::MAX);
        work.within(1, SCOPE, Counted::Charges, |inside| {
            inside.outside(|operation| operation.checkpoint(100))?;
            inside.checkpoint(1)
        })
        .expect("the allowance is not charged outside it");
        assert_eq!(work.spent(), 101);
    }

    #[test]
    fn a_phase_and_bytes_are_checkpoints() {
        let mut work = Work::new(u64::MAX);
        work.phase(RunPhase::Elf).expect("no units");
        work.bytes(WORK_BLOCK + 1).expect("two blocks");
        assert_eq!(work.position().phase, RunPhase::Elf);
        assert_eq!(work.spent(), 2);
    }
}
