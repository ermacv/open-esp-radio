//! Size every used hart's task stack once from the first ELF, then verify
//! the final ELF without retries, by the interrupt stacks' rule
//! (`isr_stacks`).
//!
//! A hart whose bound is proven takes `align16(ceil(bound * (100 + margin) /
//! 100))`, the margin the stack policy's or the image's; a hart whose bound
//! is not proven takes the size its image declares for it
//! (`[package.metadata.open-radio.harts.<hart>] stack`). A size has one source: a
//! declaration where the bound is proven, or neither a proof nor a
//! declaration, fails the build. The guard below the stack is the policy's,
//! placed unless the image declines it (its `guard`), and lies apart
//! from the stack's bytes; what limits the allocation is the region the
//! stacks lie in.

use crate::{Result, stack::StackAudit};
use oer_build_chip_facts::RuntimeRegion;
use oer_build_chip_facts::stacks::Stack;
use oer_build_chip_profile::policy::StackPolicy;
use oer_portable_values_address_space::{Address, Image, Offset};
use serde::{Deserialize, Serialize};

/// The key of a hart's task stack in an image's declaration of the hart.
pub const DECLARATION: &str = "stack";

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

/// How the image names `hart` in its declarations: `boot` or its number.
fn hart_name(audit: &StackAudit, hart: u32) -> String {
    if Some(hart) == audit.boot_hart {
        "boot".to_owned()
    } else {
        hart.to_string()
    }
}

/// Write the runtime's stack report into `directory`, then [`select`]:
/// a refusal leaves the report beside it.
pub(super) fn report_and_select(
    fs: &dyn oer_host_os_files::FileSystem,
    directory: &std::path::Path,
    audit: &StackAudit,
    policy: &StackPolicy,
) -> Result<Vec<Allocation>> {
    crate::write_over(
        fs,
        directory.join(oer_build_image_report::stacks_file(
            oer_build_image_report::CheckedElf::Runtime,
        )),
        audit.render().as_bytes(),
    )?;
    select(audit, policy)
}

pub(super) fn select(audit: &StackAudit, policy: &StackPolicy) -> Result<Vec<Allocation>> {
    let roots = policy.runtime_stacks();
    roots
        .into_iter()
        .map(|root| {
            let hart = root.hart.ok_or("runtime task root has no hart")?;
            let stack = stack_of(audit, hart)?;
            let proven = proven(stack, &audit.coverage);
            let name = hart_name(audit, hart);
            let declaration = policy.image_stack(hart, Stack::Main).size.declared();
            let bytes = match (proven, declaration) {
                (Some(bound), Some(declaration)) => {
                    return Err(format!(
                        "hart {name}'s task stack has a proven bound of {} bytes, which \
                         sizes it; its declared size {declaration} in \
                         `[package.metadata.open-radio.harts.{name}] {DECLARATION}` is a second \
                         source: remove `bytes` from it",
                        bound.get(),
                    )
                    .into());
                }
                (Some(bound), None) => {
                    // A frameless root still takes the stack pointer's
                    // aligned word: a used stack is never empty.
                    // The reported bound leaves the analysis here: the
                    // policy counts the margin in its own width.
                    oer_build_chip_profile::policy::with_margin(
                        u64::from(bound.get()),
                        policy.margin_percent(hart, Stack::Main)?,
                    )?
                    .max(16)
                }
                (None, Some(declaration)) => u64::from(declaration),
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
                         bytes = <bytes> }}` under `[package.metadata.open-radio.harts.{name}]`, or close \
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
                guard_bytes: policy.guard_bytes(hart, Stack::Main)?,
                first_bound: proven.map(|bound| u64::from(bound.get())),
            })
        })
        .collect()
}

/// Refuse a hart whose task stack lies in cached memory while a code of it reaches one of `marked`:
/// what runs without the cache runs on its caller's stack, so the stack has to lie where the code does.
/// An interrupt's stack lies in the SRAM always.
///
/// # Errors
/// The first such hart, with the path from its root to the marked function.
pub(super) fn beside_uncached(
    audit: &StackAudit,
    policy: &StackPolicy,
    marked: &[Address<Image>],
    chip: RuntimeRegion,
    name_of: impl Fn(Address<Image>) -> String,
) -> Result<()> {
    for stack in &audit.stacks {
        let Some(hart) = stack.hart else { continue };
        match policy.stack_region(hart, chip) {
            RuntimeRegion::Sram => continue,
            RuntimeRegion::Psram => {}
        }
        let bound = &stack.linked.1;
        let Some(&reached) = marked.iter().find(|root| bound.reached.contains(root)) else {
            continue;
        };
        let path: Vec<_> = core::iter::once(stack.root.clone())
            .chain(
                bound
                    .witness(reached)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(step, _)| name_of(step)),
            )
            .collect();
        let name = hart_name(audit, hart);
        return Err(format!(
            "{} must run without the cache, and hart {name} calls it on its task stack, which \
             lies in the PSRAM: {}; lay the stack into the SRAM, `{DECLARATION} = {{ region = \
             \"sram\" }}` under `[package.metadata.open-radio.harts.{name}]`, or call it from a \
             level's task, whose stack is an interrupt's",
            name_of(reached),
            path.join(" -> ")
        )
        .into());
    }
    Ok(())
}

/// The bound of `stack`, where it is proven: complete and reaching no
/// function whose frame is unknown (`coverage`: without a frame record and
/// without its one review).
///
/// A complete bound has no unresolved site: the analysis gives `bytes` only
/// when its walk left nothing unresolved (`oer_build_image_stack`'s one
/// constructor of `Bound`), and the stack's sites are that walk's.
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
/// (`isr_stacks::verify_bound`): the second link changes only the stack's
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
    use crate::stack::tests::{image, named, policy_with, program, stack};
    use oer_build_chip_profile::image_harts::{ImageHart, ImageStack, StackGuard, StackSize};

    /// `policy` of an image that declares its hart 0's task stack so.
    fn with(policy: &StackPolicy, stack: ImageStack) -> StackPolicy {
        let mut hart = ImageHart::plain(0);
        hart.stack = stack;
        policy.for_image(&[hart]).unwrap()
    }

    fn declared(bytes: u32) -> ImageStack {
        ImageStack {
            size: StackSize::Declared { bytes },
            guard: StackGuard::Placed,
        }
    }

    const HEAD: &str = "max_move_bytes=4096\nmax_copy_bytes=512\nmax_future_own_bytes=512\n\
        stack_margin_percent=0\nanalysis_stack_bytes=1024\n\
        stack_guard_bytes={0=1024,1=1024,2=1024,3=1024,4=1024,5=1024,6=1024}\n";

    #[test]
    fn an_unproven_stack_needs_its_declared_size_and_the_refusal_names_the_site() {
        use crate::stack::tests::{TEXT, call};

        let (reviews, policy) = policy_with(
            &format!(
                "{}\
                 [core.0.stack]\nroot='runtime_main'\n\
                 [core.0.interrupt_stack]\n",
                HEAD.replace(",1=1024,2=1024,3=1024,4=1024,5=1024,6=1024", "")
            ),
            "",
        );
        let mut code = program(true);
        code[0].words[2] = call(TEXT + 8, TEXT + 36);
        let image = image(&code, &named(&stack(0, 0, 1024)));
        let mut audit =
            StackAudit::of(&reviews, &image, &policy, &policy.runtime_stacks()).unwrap();
        // The fixture has no chip contract; its boot hart is hart 0.
        audit.boot_hart = Some(0);

        // The refusal leaves the report in the output directory.
        {
            use oer_host_os_files::FileSystem as _;
            let out = oer_host_os_files::Memory::new();
            let directory = std::path::Path::new("/out");
            out.create_dir(directory).unwrap();
            let error = report_and_select(&out, directory, &audit, &policy)
                .unwrap_err()
                .to_string();
            for detail in [
                "runtime_main",
                "1 unresolved sites",
                "0x00001030",
                "in indirect",
                "stack = { bytes = <bytes> }",
                "no further link attempted",
            ] {
                assert!(error.contains(detail), "missing {detail}: {error}");
            }
            let report = out
                .read(&directory.join(oer_build_image_report::stacks_file(
                    oer_build_image_report::CheckedElf::Runtime,
                )))
                .unwrap();
            assert_eq!(String::from_utf8(report).unwrap(), audit.render());
        }
        // Declared, it takes the declared size and the policy's guard.
        assert_eq!(
            select(&audit, &with(&policy, declared(4096))).unwrap(),
            [Allocation {
                hart: 0,
                bytes: 4096,
                guard_bytes: 1024,
                first_bound: None
            }]
        );
    }

    #[test]
    fn a_proven_stack_takes_its_margin_and_refuses_a_declaration() {
        let (reviews, policy) = policy_with(
            &format!(
                "{}\
                 [core.0.stack]\nroot='runtime_main'\n\
                 [core.0.interrupt_stack]\n",
                HEAD.replace("stack_margin_percent=0", "stack_margin_percent=50")
                    .replace(",1=1024,2=1024,3=1024,4=1024,5=1024,6=1024", "")
            ),
            "",
        );
        let image = image(&program(true), &named(&stack(0, 0, 1024)));
        let audit = StackAudit::of(&reviews, &image, &policy, &policy.runtime_stacks()).unwrap();
        let bound = u64::from(audit.stacks[0].linked.1.bytes.unwrap().get());
        let planned = select(&audit, &policy).unwrap();
        assert_eq!(
            u64::from(planned[0].bytes),
            (bound * 150).div_ceil(100).next_multiple_of(16).max(16)
        );
        assert_eq!(planned[0].first_bound, Some(bound));
        // The image's own margin, zero included, stands in the policy's place.
        let bare = with(
            &policy,
            ImageStack {
                size: StackSize::Proven {
                    margin_percent: Some(0),
                },
                guard: StackGuard::Declined,
            },
        );
        let bare = select(&audit, &bare).unwrap();
        assert_eq!(bare[0].guard_bytes, 0);
        assert_eq!(u64::from(bare[0].bytes), bound.next_multiple_of(16).max(16));
        let error = select(&audit, &with(&policy, declared(4096)))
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
            "{head}[core.0.stack]\nroot='runtime_main'\n\
             [core.0.interrupt_stack]\n"
        );
        let review = "[[reviewed]]\nsymbols = [\"asm_entry\"]\ncategory = \"assembly\"\n\
                      source = \"entry.rs\"\nreason = \"naked entry\"\n";
        for (reviews, proven) in [("", false), (review, true)] {
            let (reviews, policy) = policy_with(&source, reviews);
            let image = image(&code, &named(&stack(0, 0, 1024)));
            let mut audit =
                StackAudit::of(&reviews, &image, &policy, &policy.runtime_stacks()).unwrap();
            audit.boot_hart = Some(0);
            // The walk itself is complete either way.
            assert!(audit.stacks[0].linked.1.bytes.is_some());
            let selected = select(&audit, &policy);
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
                let sized = select(&audit, &with(&policy, declared(256))).unwrap();
                assert_eq!((sized[0].bytes, sized[0].first_bound), (256, None));
            }
        }
    }

    /// Only a hart whose stack lies in the PSRAM and whose root reaches the marked function is refused.
    #[test]
    fn a_marked_function_is_not_called_on_a_stack_in_the_psram() {
        let source = format!(
            "{}[core.0.stack]\nroot='runtime_main'\n[core.0.interrupt_stack]\n",
            HEAD.replace(",1=1024,2=1024,3=1024,4=1024,5=1024,6=1024", "")
        );
        let (reviews, policy) = policy_with(&source, "");
        let image = image(&program(true), &named(&stack(0, 0, 1024)));
        let mut audit =
            StackAudit::of(&reviews, &image, &policy, &policy.runtime_stacks()).unwrap();
        audit.boot_hart = Some(0);
        let bound = &audit.stacks[0].linked.1;
        let called = *bound
            .reached
            .iter()
            .find(|function| **function != bound.root)
            .unwrap();
        let elsewhere = Address::new(0xffff_fffc);
        assert!(!bound.reached.contains(&elsewhere));
        let name = |function: Address<Image>| {
            if function == called {
                "walk".to_owned()
            } else {
                "a step".to_owned()
            }
        };
        let (sram, psram) = (RuntimeRegion::Sram, RuntimeRegion::Psram);
        let placed = |region| {
            let mut hart = ImageHart::plain(0);
            hart.region = region;
            policy.for_image(&[hart]).unwrap()
        };
        // The image's word of the region stands before the chip's.
        for (own, chip, marked, refused) in [
            (None, psram, called, true),
            (Some(psram), sram, called, true),
            (Some(sram), psram, called, false),
            (None, sram, called, false),
            (None, psram, elsewhere, false),
        ] {
            let answer = beside_uncached(&audit, &placed(own), &[marked], chip, name);
            assert_eq!(answer.is_err(), refused, "{own:?} {chip:?} {marked:?}");
            if let Err(error) = answer {
                let error = error.to_string();
                for word in [
                    "walk must run without the cache",
                    "hart boot",
                    "runtime_main -> ",
                    "stack = { region = \"sram\" }",
                ] {
                    assert!(error.contains(word), "{word}: {error}");
                }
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
                    source.push_str(&format!(
                        "[core.{hart}.stack]\nroot='{root}'\n[core.{hart}.interrupt_stack]\n"
                    ));
                } else {
                    source.push_str(&format!("[core.{hart}.stack]\nunused=true\n[core.{hart}.interrupt_stack]\nunused=true\n"));
                }
            }
            let (reviews, policy) = policy_with(&source, "");
            let first = image(
                &program(true),
                &named(&[stack(0, 0, 1024), stack(last, 1024, 1024)].concat()),
            );
            let audit =
                StackAudit::of(&reviews, &first, &policy, &policy.runtime_stacks()).unwrap();
            let planned = select(&audit, &policy).unwrap();
            assert_eq!(
                planned
                    .iter()
                    .map(|a| (a.hart, a.bytes))
                    .collect::<Vec<_>>(),
                [(0, 48), (last, 32)]
            );
            let final_image = image(
                &program(true),
                &named(&[stack(0, 0, 48), stack(last, 128, 32)].concat()),
            );
            let mut audit =
                StackAudit::of(&reviews, &final_image, &policy, &policy.runtime_stacks()).unwrap();
            audit.stacks.reverse();
            verify(&audit, &planned).unwrap();
            let mut duplicate = planned.clone();
            duplicate[1].hart = duplicate[0].hart;
            assert!(verify(&audit, &duplicate).is_err());
            let mut partial = policy.clone();
            partial.stack_mut(last).unwrap().root = "indirect".into();
            let partial =
                StackAudit::of(&reviews, &final_image, &partial, &partial.runtime_stacks())
                    .unwrap();
            assert!(verify(&partial, &planned).is_err());
            audit.stacks.pop();
            assert!(verify(&audit, &planned).is_err());
        }
    }
}
