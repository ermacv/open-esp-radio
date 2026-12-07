//! The per-hart task stacks of an image that declares it proven, sized once from
//! the first ELF's bound and verified on the final ELF without retries.

use crate::{Result, stack::StackAudit};
use oer_tools_chip_profile::policy::{StackPolicy, TaskStack};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Allocation {
    pub hart: u32,
    pub bytes: u32,
    /// The first ELF's proven bound.
    pub first_bound: u64,
    pub minimum_free_bytes: u32,
}

/// The allocation for the bound of the first ELF's task stack. The bound must
/// be complete and rest only on admitted assumptions.
/// Write the runtime's task-stack report into `directory`, then [`select`]:
/// a refusal leaves the report beside it.
pub(super) fn report_and_select(
    fs: &dyn oer_tools_os_durable::FileSystem,
    directory: &std::path::Path,
    audit: &StackAudit,
    policy: &StackPolicy,
) -> Result<Vec<Allocation>> {
    crate::write_over(
        fs,
        directory.join(crate::stack::RUNTIME_REPORT),
        audit.render().as_bytes(),
    )?;
    select(audit, policy)
}

pub(super) fn select(audit: &StackAudit, policy: &StackPolicy) -> Result<Vec<Allocation>> {
    policy
        .proven_task_stacks()?
        .into_iter()
        .map(|root| {
            let hart = root.hart.ok_or("runtime task root has no hart")?;
            let first_bound = proven_bound(audit, hart, "first")?;
            Ok(Allocation {
                hart,
                bytes: root.stack.proven_allocation_bytes(first_bound)?,
                first_bound,
                minimum_free_bytes: root.stack.minimum_free_bytes,
            })
        })
        .collect()
}

pub(super) fn verify(audit: &StackAudit, planned: &[Allocation]) -> Result<()> {
    if audit.stacks.len() != planned.len() {
        return Err("task hart inventory changed after relinking".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for allocation in planned {
        if !seen.insert(allocation.hart) {
            return Err("duplicate task allocation hart".into());
        }
        let stack = stack_of(audit, allocation.hart)?;
        if stack.linked.0 != u64::from(allocation.bytes) {
            return Err(format!(
                "hart {} final task allocation {} differs from planned {}",
                allocation.hart, stack.linked.0, allocation.bytes
            )
            .into());
        }
        verify_bound(allocation, proven_bound(audit, allocation.hart, "final")?)?;
    }
    Ok(())
}

fn stack_of(audit: &StackAudit, hart: u32) -> Result<&crate::stack::StackBound> {
    let mut stacks = audit.stacks.iter().filter(|stack| stack.hart == Some(hart));
    let stack = stacks
        .next()
        .ok_or_else(|| format!("hart {hart} task root missing"))?;
    if stacks.next().is_some() {
        return Err(format!("duplicate task root for hart {hart}").into());
    }
    Ok(stack)
}

fn proven_bound(audit: &StackAudit, hart: u32, which: &str) -> Result<u64> {
    let stack = stack_of(audit, hart)?;
    let bound = &stack.linked.1;
    let Some(bytes) = bound.bytes.filter(|_| stack.unresolved.is_empty()) else {
        return Err(format!(
            "hart {hart} {which} task bound from `{}` is {} + ? bytes with {} unresolved sites; no further link attempted:\n{}",
            stack.root,
            bound.partial,
            stack.unresolved.len(),
            stack.render()
        )
        .into());
    };
    if let Some(assumption) = bound
        .assumptions
        .iter()
        .find(|assumption| !crate::stack::ADMITTED.contains(assumption))
    {
        return Err(format!(
            "hart {hart} {which} task bound assumes {assumption}, which the gate does not admit"
        )
        .into());
    }
    Ok(bytes)
}

/// The final link's bound equals the first's, as for the interrupt stacks
/// (`irq_stacks::verify_bound`): the second link changes only the stack's
/// size and its symbols, no frame or edge, so a difference is a fault of
/// the analysis.
fn verify_bound(planned: &Allocation, bound: u64) -> Result<()> {
    if planned.first_bound != bound {
        return Err(format!(
            "the task stack bound changed after relinking: first link {} bytes, final link \
             {bound} bytes; the two links' bounds must be equal; allocated {} bytes; no further \
             link attempted",
            planned.first_bound, planned.bytes
        )
        .into());
    }
    let needed = bound + u64::from(planned.minimum_free_bytes);
    if needed > u64::from(planned.bytes) {
        return Err(format!(
            "the task stack after relinking: first bound {}, final bound {bound} + {} free bytes requires {needed} bytes; allocated {} bytes; no further link attempted",
            planned.first_bound, planned.minimum_free_bytes, planned.bytes
        )
        .into());
    }
    Ok(())
}

/// Where a task stack's size came from, for the report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SizeSource {
    /// The image declares the stack sized from its bound: the bound plus
    /// the reserve. The report states whether that bound is proven.
    Bound,
    /// The policy's `allocation_bytes`.
    PolicyAllocation,
    /// This hart's policy/layout default.
    PerHartDefault,
}

impl SizeSource {
    pub fn of(policy: &StackPolicy, hart: u32, linked: Option<&Allocation>) -> Self {
        if linked.is_some() {
            Self::Bound
        } else if policy
            .task_stack(hart)
            .is_some_and(|stack: &TaskStack| stack.allocation_bytes.is_some())
        {
            Self::PolicyAllocation
        } else {
            Self::PerHartDefault
        }
    }
}

impl std::fmt::Display for SizeSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Bound => "the bound plus the policy's minimum free bytes",
            Self::PolicyAllocation => "the policy's allocation_bytes",
            Self::PerHartDefault => "the per-hart policy/layout default",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planned() -> Allocation {
        Allocation {
            hart: 0,
            bytes: 17264,
            first_bound: 880,
            minimum_free_bytes: 16384,
        }
    }

    #[test]
    fn an_equal_bound_passes_and_one_byte_apart_fails_with_both_bounds() {
        verify_bound(&planned(), 880).unwrap();
        for changed in [879, 881] {
            let error = verify_bound(&planned(), changed).unwrap_err().to_string();
            for figure in [
                "first link 880 bytes",
                &format!("final link {changed} bytes"),
                "must be equal",
                "allocated 17264 bytes",
            ] {
                assert!(error.contains(figure), "{error}");
            }
        }
    }

    #[test]
    fn an_equal_bound_that_does_not_fit_its_reserve_stops_with_figures() {
        let mut planned = planned();
        planned.bytes = 17_000;
        let error = verify_bound(&planned, 880).unwrap_err().to_string();
        for figure in ["880", "16384", "17264", "17000", "no further link"] {
            assert!(error.contains(figure), "{error}");
        }
    }

    #[test]
    fn the_size_source_names_where_the_size_came_from() {
        let fs = oer_tools_os_durable::Memory::new();
        let path = std::path::Path::new("/repository/chips/esp32s31/facts/stack.toml");
        fs.put(
            path,
            include_bytes!("../../../../../chips/esp32s31/facts/stack.toml"),
        )
        .unwrap();
        let policy = StackPolicy::load(&fs, path).unwrap();
        assert_eq!(SizeSource::of(&policy, 0, None), SizeSource::PerHartDefault);
        assert_eq!(
            SizeSource::of(&policy, 0, Some(&planned())),
            SizeSource::Bound
        );
        let mut explicit = policy.clone();
        explicit.task_stack_mut(0).unwrap().allocation_bytes = Some(1 << 20);
        assert_eq!(
            SizeSource::of(&explicit, 0, None),
            SizeSource::PolicyAllocation
        );
    }
}

#[cfg(test)]
mod hart_tests {
    use super::*;
    use crate::stack::tests::{image, policy_with, program};

    #[test]
    fn an_unresolved_task_bound_names_the_call_site_and_its_function() {
        use crate::stack::tests::{TEXT, call};

        let (fs, policy) = policy_with(
            "schema=6\ncoverage_policy='coverage.toml'\nmax_move_bytes=4096\n\
             [core.0.task_stack]\nroot='runtime_main'\nstorage_symbol='task_0'\n\
             minimum_free_bytes=16\n[core.0.interrupt_stack]\n",
            "",
        );
        let mut code = program(true);
        code[0].words[2] = call(TEXT + 8, TEXT + 36);
        let image = image(&code, &[("task_0", 0, 1024)]);
        let audit = StackAudit::of(&fs, &image, &policy, &policy.runtime_task_stacks()).unwrap();

        // The refusal leaves the report in the output directory.
        {
            use oer_tools_os_durable::FileSystem as _;
            let out = oer_tools_os_durable::Memory::new();
            let directory = std::path::Path::new("/out");
            out.create_dir(directory).unwrap();
            let error = report_and_select(&out, directory, &audit, &policy)
                .unwrap_err()
                .to_string();
            assert!(error.contains("unresolved sites"), "{error}");
            let report = out
                .read(&directory.join(crate::stack::RUNTIME_REPORT))
                .unwrap();
            assert_eq!(String::from_utf8(report).unwrap(), audit.render());
        }
        for which in ["first", "final"] {
            let error = proven_bound(&audit, 0, which).unwrap_err().to_string();
            for detail in [
                which,
                "runtime_main",
                "1 unresolved sites",
                "0x00001030",
                "in indirect",
                "no further link attempted",
            ] {
                assert!(error.contains(detail), "missing {detail}: {error}");
            }
        }
    }

    #[test]
    fn relink_selection_and_verification_are_keyed_by_hart() {
        for harts in [3, 7] {
            let last = harts - 1;
            let mut source =
                String::from("schema=6\ncoverage_policy='coverage.toml'\nmax_move_bytes=4096\n");
            for hart in 0..harts {
                if hart == 0 || hart == last {
                    let root = if hart == 0 { "runtime_main" } else { "leaf" };
                    source.push_str(&format!("[core.{hart}.task_stack]\nroot='{root}'\nstorage_symbol='task_{hart}'\nminimum_free_bytes=16\n[core.{hart}.interrupt_stack]\n"));
                } else {
                    source.push_str(&format!("[core.{hart}.task_stack]\nunused=true\n[core.{hart}.interrupt_stack]\nunused=true\n"));
                }
            }
            let (fs, policy) = policy_with(&source, "");
            let first_name = format!("task_{}", 0);
            let last_name = format!("task_{last}");
            let first = image(
                &program(true),
                &[
                    (first_name.as_str(), 0, 1024),
                    (last_name.as_str(), 1024, 1024),
                ],
            );
            let audit =
                StackAudit::of(&fs, &first, &policy, &policy.runtime_task_stacks()).unwrap();
            let planned = select(&audit, &policy).unwrap();
            assert_eq!(
                planned
                    .iter()
                    .map(|a| (a.hart, a.bytes))
                    .collect::<Vec<_>>(),
                [(0, 64), (last, 48)]
            );
            let final_image = image(
                &program(true),
                &[(first_name.as_str(), 0, 64), (last_name.as_str(), 128, 48)],
            );
            let mut audit =
                StackAudit::of(&fs, &final_image, &policy, &policy.runtime_task_stacks()).unwrap();
            audit.stacks.reverse();
            verify(&audit, &planned).unwrap();
            let mut duplicate = planned.clone();
            duplicate[1].hart = duplicate[0].hart;
            assert!(verify(&audit, &duplicate).is_err());
            let mut partial = policy.clone();
            partial.task_stack_mut(last).unwrap().root = "indirect".into();
            let partial =
                StackAudit::of(&fs, &final_image, &partial, &partial.runtime_task_stacks())
                    .unwrap();
            assert!(verify(&partial, &planned).is_err());
            audit.stacks.pop();
            assert!(verify(&audit, &planned).is_err());
        }
    }
}
