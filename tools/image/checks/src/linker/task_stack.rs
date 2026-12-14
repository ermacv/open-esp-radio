//! Size every used hart's task stack once from the first ELF, then verify
//! the final ELF without retries, by the interrupt stacks' rule
//! (`irq_stacks`).
//!
//! A hart whose bound is proven takes `align16(ceil(bound * (100 + margin) /
//! 100))`, the margin the stack policy's or the image's; a hart whose bound
//! is not proven takes the size its image declares
//! (`[package.metadata.open-radio] task-stack`). A size has one source: a
//! declaration where the bound is proven, or neither a proof nor a
//! declaration, fails the build. The guard below the stack is the policy's,
//! placed unless the image declines it (`task-stack-guard`), and lies apart
//! from the stack's bytes; what limits the allocation is the region the
//! stacks lie in.

use crate::{Result, stack::StackAudit};
use oer_tools_analysis_riscv_decode::Offset;
use oer_tools_chip_profile::policy::StackPolicy;
use serde::{Deserialize, Serialize};

/// The key an image declares its unproven task stacks' sizes under.
pub const DECLARATION: &str = "task-stack";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Allocation {
    pub hart: u32,
    /// The stack's bytes, above its guard.
    pub bytes: u32,
    /// The guard below the stack, zero where the image declines it.
    pub guard_bytes: u32,
    /// The first link's bound, where proven; the final link's must equal it.
    pub first_bound: Option<u64>,
}

/// The size an image declares for the task stack of a hart whose bound is
/// not proven: the stack's bytes above its guard.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredTaskStack {
    pub hart: u32,
    pub bytes: u32,
}

/// How the image names `hart` in its declarations: `boot` or its number.
fn hart_name(audit: &StackAudit, hart: u32) -> String {
    if Some(hart) == audit.boot_hart {
        "boot".to_owned()
    } else {
        hart.to_string()
    }
}

/// Write the runtime's task-stack report into `directory`, then [`select`]:
/// a refusal leaves the report beside it.
pub(super) fn report_and_select(
    fs: &dyn oer_tools_os_durable::FileSystem,
    directory: &std::path::Path,
    audit: &StackAudit,
    policy: &StackPolicy,
    declared: &[DeclaredTaskStack],
) -> Result<Vec<Allocation>> {
    crate::write_over(
        fs,
        directory.join(oer_tools_image_report::task_stacks_file(
            oer_tools_image_report::CheckedElf::Runtime,
        )),
        audit.render().as_bytes(),
    )?;
    select(audit, policy, declared)
}

pub(super) fn select(
    audit: &StackAudit,
    policy: &StackPolicy,
    declared: &[DeclaredTaskStack],
) -> Result<Vec<Allocation>> {
    let roots = policy.runtime_task_stacks();
    for declaration in declared {
        if !roots.iter().any(|root| root.hart == Some(declaration.hart)) {
            return Err(format!(
                "`{DECLARATION}` declares hart {}'s task stack, which the image does not use",
                hart_name(audit, declaration.hart)
            )
            .into());
        }
    }
    roots
        .into_iter()
        .map(|root| {
            let hart = root.hart.ok_or("runtime task root has no hart")?;
            let stack = stack_of(audit, hart)?;
            let proven = proven(stack, &audit.coverage);
            let name = hart_name(audit, hart);
            let declaration = declared.iter().find(|declaration| declaration.hart == hart);
            let bytes = match (proven, declaration) {
                (Some(bound), Some(declaration)) => {
                    return Err(format!(
                        "hart {name}'s task stack has a proven bound of {} bytes, which \
                         sizes it; its declared size {} in `[package.metadata.open-radio] \
                         {DECLARATION}` is a second source: remove `{name}` from it",
                        bound.get(),
                        declaration.bytes
                    )
                    .into());
                }
                (Some(bound), None) => {
                    // A frameless root still takes the stack pointer's
                    // aligned word: a used stack is never empty.
                    // The reported bound leaves the analysis here: the
                    // policy counts the margin in its own width.
                    oer_tools_chip_profile::policy::with_margin(
                        u64::from(bound.get()),
                        policy.stack_margin_percent()?,
                    )?
                    .max(16)
                }
                (None, Some(declaration)) => u64::from(declaration.bytes),
                (None, None) => {
                    let unknown: Vec<&str> = stack
                        .linked
                        .1
                        .reached
                        .iter()
                        .filter_map(|function| audit.coverage.unreviewed_at.get(function))
                        .map(String::as_str)
                        .collect();
                    return Err(format!(
                        "hart {name}'s task stack from `{}` has no proven bound ({} bytes{}, \
                         {} unresolved sites, {} reached functions without a frame record or \
                         its review: {}); declare its size as `{DECLARATION} = {{ \
                         {name} = <bytes> }}` under `[package.metadata.open-radio]`, or close \
                         the sites and review the functions; no further link attempted:\n{}",
                        stack.root,
                        stack.linked.1.bytes.unwrap_or(stack.linked.1.partial).get(),
                        if stack.linked.1.bytes.is_some() {
                            ""
                        } else {
                            " + ?"
                        },
                        stack.unresolved.len(),
                        unknown.len(),
                        unknown.join(", "),
                        stack.render()
                    )
                    .into());
                }
            };
            Ok(Allocation {
                hart,
                bytes: u32::try_from(bytes)
                    .map_err(|_| format!("hart {name}'s task stack of {bytes} bytes"))?,
                guard_bytes: policy.task_stack_guard_bytes(hart)?,
                first_bound: proven.map(|bound| u64::from(bound.get())),
            })
        })
        .collect()
}

/// The bound of `stack`, where it is proven: complete and reaching no
/// function whose frame is unknown (`coverage`: without a frame record and
/// without its one review).
///
/// A complete bound has no unresolved site: the analysis gives `bytes` only
/// when its walk left nothing unresolved (`oer_tools_image_stack`'s one
/// constructor of `Bound`), and the stack's sites are that walk's. Every
/// assumption is admitted (`crate::stack::ADMITTED`, held at compile time).
fn proven(stack: &crate::stack::StackBound, coverage: &crate::stack::Coverage) -> Option<Offset> {
    let bound = &stack.linked.1;
    bound.bytes.filter(|_| {
        !bound
            .reached
            .iter()
            .any(|function| coverage.unreviewed_at.contains_key(function))
    })
}

pub(super) fn verify(audit: &StackAudit, planned: &[Allocation]) -> Result<()> {
    if audit
        .stacks
        .iter()
        .filter(|stack| stack.hart.is_some())
        .count()
        != planned.len()
    {
        return Err("task hart inventory changed after relinking".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for allocation in planned {
        if !seen.insert(allocation.hart) {
            return Err("duplicate task allocation hart".into());
        }
        let stack = stack_of(audit, allocation.hart)?;
        if stack.linked.0 != Offset::new(allocation.bytes) {
            return Err(format!(
                "hart {} final task allocation {} differs from planned {}",
                allocation.hart,
                stack.linked.0.get(),
                allocation.bytes
            )
            .into());
        }
        if let Some(first) = allocation.first_bound {
            verify_bound(allocation, first, proven(stack, &audit.coverage))?;
        }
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

/// The final link's bound equals the first's, as for the interrupt stacks
/// (`irq_stacks::verify_bound`): the second link changes only the stack's
/// size and its symbols, no frame or edge, so a difference is a fault of
/// the analysis.
fn verify_bound(planned: &Allocation, first: u64, last: Option<Offset>) -> Result<()> {
    // The record's number against the final link's bound.
    let last = last.map(|bound| u64::from(bound.get()));
    if last != Some(first) {
        return Err(format!(
            "the task stack bound changed after relinking: first link {first} bytes, final \
             link {}; the two links' bounds must be equal; allocated {} bytes; no further link \
             attempted",
            last.map_or_else(|| "unproven".to_owned(), |bytes| format!("{bytes} bytes")),
            planned.bytes
        )
        .into());
    }
    if first > u64::from(planned.bytes) {
        return Err(format!(
            "the task stack after relinking: bound {first} bytes; allocated {} bytes; no further \
             link attempted",
            planned.bytes
        )
        .into());
    }
    Ok(())
}

/// Where a task stack's size came from, for the report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SizeSource {
    /// Its proven bound with the margin.
    Bound,
    /// The image's declaration.
    Declared,
}

impl SizeSource {
    pub fn of(allocation: &Allocation) -> Self {
        if allocation.first_bound.is_some() {
            Self::Bound
        } else {
            Self::Declared
        }
    }
}

impl std::fmt::Display for SizeSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Bound => "its proven bound with the margin",
            Self::Declared => "the image's declared size",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planned() -> Allocation {
        Allocation {
            hart: 0,
            bytes: 976,
            guard_bytes: 1024,
            first_bound: Some(880),
        }
    }

    #[test]
    fn an_equal_bound_passes_and_one_byte_apart_fails_with_both_bounds() {
        verify_bound(&planned(), 880, Some(Offset::new(880))).unwrap();
        for changed in [879, 881] {
            let error = verify_bound(&planned(), 880, Some(Offset::new(changed)))
                .unwrap_err()
                .to_string();
            for figure in [
                "first link 880 bytes",
                &format!("final link {changed} bytes"),
                "must be equal",
                "allocated 976 bytes",
            ] {
                assert!(error.contains(figure), "{error}");
            }
        }
        let error = verify_bound(&planned(), 880, None).unwrap_err().to_string();
        assert!(error.contains("final link unproven"), "{error}");
    }

    #[test]
    fn an_equal_bound_that_does_not_fit_its_allocation_stops_with_figures() {
        let mut planned = planned();
        planned.bytes = 800;
        let error = verify_bound(&planned, 880, Some(Offset::new(880)))
            .unwrap_err()
            .to_string();
        for figure in ["880", "800", "no further link"] {
            assert!(error.contains(figure), "{error}");
        }
    }

    #[test]
    fn the_size_source_names_where_the_size_came_from() {
        assert_eq!(SizeSource::of(&planned()), SizeSource::Bound);
        let declared = Allocation {
            first_bound: None,
            ..planned()
        };
        assert_eq!(SizeSource::of(&declared), SizeSource::Declared);
    }
}

#[cfg(test)]
mod hart_tests {
    use super::*;
    use crate::stack::tests::{image, policy_with, program};

    const HEAD: &str = "schema=6\ncoverage_policy='coverage.toml'\nmax_move_bytes=4096\n\
        stack_margin_percent=0\nanalysis_task_stack_bytes=1024\n\
        task_stack_guard_bytes={0=1024,1=1024,2=1024,3=1024,4=1024,5=1024,6=1024}\n";

    #[test]
    fn an_unproven_task_stack_needs_its_declared_size_and_the_refusal_names_the_site() {
        use crate::stack::tests::{TEXT, call};

        let (fs, policy) = policy_with(
            &format!(
                "{}\
                 [core.0.task_stack]\nroot='runtime_main'\nstorage_symbol='task_0'\n\
                 [core.0.interrupt_stack]\n",
                HEAD.replace(",1=1024,2=1024,3=1024,4=1024,5=1024,6=1024", "")
            ),
            "",
        );
        let mut code = program(true);
        code[0].words[2] = call(TEXT + 8, TEXT + 36);
        let image = image(&code, &[("task_0", 0, 1024)]);
        let mut audit =
            StackAudit::of(&fs, &image, &policy, &policy.runtime_task_stacks()).unwrap();
        // The fixture has no chip contract; its boot hart is hart 0.
        audit.boot_hart = Some(0);

        // The refusal leaves the report in the output directory.
        {
            use oer_tools_os_durable::FileSystem as _;
            let out = oer_tools_os_durable::Memory::new();
            let directory = std::path::Path::new("/out");
            out.create_dir(directory).unwrap();
            let error = report_and_select(&out, directory, &audit, &policy, &[])
                .unwrap_err()
                .to_string();
            for detail in [
                "runtime_main",
                "1 unresolved sites",
                "0x00001030",
                "in indirect",
                "task-stack = { boot = <bytes> }",
                "no further link attempted",
            ] {
                assert!(error.contains(detail), "missing {detail}: {error}");
            }
            let report = out
                .read(&directory.join(oer_tools_image_report::task_stacks_file(
                    oer_tools_image_report::CheckedElf::Runtime,
                )))
                .unwrap();
            assert_eq!(String::from_utf8(report).unwrap(), audit.render());
        }
        // Declared, it takes the declared size and the policy's guard.
        let declared = [DeclaredTaskStack {
            hart: 0,
            bytes: 4096,
        }];
        assert_eq!(
            select(&audit, &policy, &declared).unwrap(),
            [Allocation {
                hart: 0,
                bytes: 4096,
                guard_bytes: 1024,
                first_bound: None
            }]
        );
        // A declaration for a hart the image does not run is refused.
        let error = select(
            &audit,
            &policy,
            &[DeclaredTaskStack {
                hart: 1,
                bytes: 4096,
            }],
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("does not use"), "{error}");
    }

    #[test]
    fn a_proven_task_stack_takes_its_margin_and_refuses_a_declaration() {
        let (fs, policy) = policy_with(
            &format!(
                "{}\
                 [core.0.task_stack]\nroot='runtime_main'\nstorage_symbol='task_0'\n\
                 [core.0.interrupt_stack]\n",
                HEAD.replace("stack_margin_percent=0", "stack_margin_percent=50")
                    .replace(",1=1024,2=1024,3=1024,4=1024,5=1024,6=1024", "")
            ),
            "",
        );
        let image = image(&program(true), &[("task_0", 0, 1024)]);
        let audit = StackAudit::of(&fs, &image, &policy, &policy.runtime_task_stacks()).unwrap();
        let bound = u64::from(audit.stacks[0].linked.1.bytes.unwrap().get());
        let planned = select(&audit, &policy, &[]).unwrap();
        assert_eq!(
            u64::from(planned[0].bytes),
            (bound * 150).div_ceil(100).next_multiple_of(16).max(16)
        );
        assert_eq!(planned[0].first_bound, Some(bound));
        let declined = policy.clone().with_image_guards(
            oer_tools_chip_profile::policy::StackGuard::Placed,
            oer_tools_chip_profile::policy::StackGuard::Declined,
        );
        assert_eq!(select(&audit, &declined, &[]).unwrap()[0].guard_bytes, 0);
        let error = select(
            &audit,
            &policy,
            &[DeclaredTaskStack {
                hart: 0,
                bytes: 4096,
            }],
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("second source"), "{error}");
    }

    #[test]
    fn a_bound_that_reaches_a_function_of_unknown_frame_is_not_proven() {
        use crate::stack::tests::{TEXT, call};

        // `runtime_main` calls `asm_entry`, which has no frame record.
        let mut code = program(false);
        code[0].words[2] = call(TEXT + 8, TEXT + 4 * (6 + 3 + 7));
        let head = HEAD.replace(",1=1024,2=1024,3=1024,4=1024,5=1024,6=1024", "");
        let source = format!(
            "{head}[core.0.task_stack]\nroot='runtime_main'\nstorage_symbol='task_0'\n\
             [core.0.interrupt_stack]\n"
        );
        let review = "[[reviewed]]\nsymbols = [\"asm_entry\"]\ncategory = \"assembly\"\n\
                      source = \"entry.rs\"\nreason = \"naked entry\"\n";
        for (reviews, proven) in [("", false), (review, true)] {
            let (fs, policy) = policy_with(&source, reviews);
            let image = image(&code, &[("task_0", 0, 1024)]);
            let mut audit =
                StackAudit::of(&fs, &image, &policy, &policy.runtime_task_stacks()).unwrap();
            audit.boot_hart = Some(0);
            // The walk itself is complete either way.
            assert!(audit.stacks[0].linked.1.bytes.is_some());
            let selected = select(&audit, &policy, &[]);
            if proven {
                assert!(selected.unwrap()[0].first_bound.is_some());
            } else {
                let error = selected.unwrap_err().to_string();
                assert!(
                    error.contains(
                        "1 reached functions without a frame record or its review: asm_entry"
                    ),
                    "{error}"
                );
                let declared = select(
                    &audit,
                    &policy,
                    &[DeclaredTaskStack {
                        hart: 0,
                        bytes: 256,
                    }],
                )
                .unwrap();
                assert_eq!((declared[0].bytes, declared[0].first_bound), (256, None));
            }
        }
    }

    #[test]
    fn relink_selection_and_verification_are_keyed_by_hart() {
        for harts in [3, 7] {
            let last = harts - 1;
            let mut source = HEAD.to_owned();
            if harts == 3 {
                source = source.replace(",3=1024,4=1024,5=1024,6=1024", "");
            }
            for hart in 0..harts {
                if hart == 0 || hart == last {
                    let root = if hart == 0 { "runtime_main" } else { "leaf" };
                    source.push_str(&format!("[core.{hart}.task_stack]\nroot='{root}'\nstorage_symbol='task_{hart}'\n[core.{hart}.interrupt_stack]\n"));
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
            let planned = select(&audit, &policy, &[]).unwrap();
            assert_eq!(
                planned
                    .iter()
                    .map(|a| (a.hart, a.bytes))
                    .collect::<Vec<_>>(),
                [(0, 48), (last, 32)]
            );
            let final_image = image(
                &program(true),
                &[(first_name.as_str(), 0, 48), (last_name.as_str(), 128, 32)],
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
