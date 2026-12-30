//! Per-hart stack placement, symbol tables and exact assembly coverage.

use alloc::{format, string::String, vec::Vec};

use oer_build_chip_facts::roots::entry_symbols;
use oer_build_chip_facts::stacks::{Stack, Symbol, size_variable, symbol};
use oer_build_chip_facts::{Result, Vectors, sections::LinkSymbols};

/// The first lines of the coverage reviews: what they are made from.
const COVERAGE_HEADER: &str = "# @generated from the chip facts, the family's `[[sections]]` and\n\
     # soc/espressif/family/contracts/layout/stack-coverage-reviews.toml.\n";

/// Every name of one hart's stacks ([`oer_build_chip_facts::stacks`]).
pub(crate) struct Names {
    pub(crate) isr_bottom: String,
    pub(crate) isr_top: String,
    pub(crate) isr_guard_end: String,
    pub(crate) isr_guard_bytes: String,
    pub(crate) isr_bytes: String,
    pub(crate) task_guard: String,
    pub(crate) task_bottom: String,
    pub(crate) task_top: String,
    pub(crate) task_guard_bytes: String,
    pub(crate) task_bytes: String,
}

impl Names {
    pub(crate) fn of(hart: u32) -> Self {
        Self {
            isr_bottom: symbol(hart, Symbol::Bottom(Stack::Isr)),
            isr_top: symbol(hart, Symbol::Top(Stack::Isr)),
            isr_guard_end: symbol(hart, Symbol::IsrGuardEnd),
            isr_guard_bytes: symbol(hart, Symbol::GuardBytes(Stack::Isr)),
            isr_bytes: size_variable(hart, Stack::Isr),
            task_guard: symbol(hart, Symbol::GuardStart),
            task_bottom: symbol(hart, Symbol::Bottom(Stack::Main)),
            task_top: symbol(hart, Symbol::Top(Stack::Main)),
            task_guard_bytes: symbol(hart, Symbol::GuardBytes(Stack::Main)),
            task_bytes: size_variable(hart, Stack::Main),
        }
    }
}

/// Macros expanding inside the runtime's existing extern block and into
/// an array of addresses. No additional unsafe declaration is emitted.
/// Guard sizes use two SRAM markers: a Rust static's address cannot
/// represent the absolute zero used for an omitted guard.
pub fn symbols(vectors: &Vectors) -> String {
    let mut text = String::from(
        "// Generated from the chip hart geometry.\nmacro_rules! stack_markers { () => {\n",
    );
    for hart in 0..vectors.harts {
        let Names {
            isr_bottom,
            isr_top,
            isr_guard_end,
            task_guard,
            task_bottom,
            task_top,
            ..
        } = Names::of(hart);
        for name in [
            isr_bottom,
            isr_top,
            isr_guard_end,
            task_guard,
            task_bottom,
            task_top,
        ] {
            add_line!(text, "safe static {name}: [u8; 0];");
        }
    }
    text.push_str("}; }\nmacro_rules! stack_addresses { () => { [\n");
    for hart in 0..vectors.harts {
        let Names {
            isr_bottom,
            isr_guard_end,
            task_guard,
            task_bottom,
            task_top,
            ..
        } = Names::of(hart);
        add_line!(
            text,
            "HartStacks {{ #[cfg(stack_paint)] task: range(addr_of!({task_bottom}), addr_of!({task_top})), #[cfg(isr_stack_guard)] guard: range(addr_of!({isr_bottom}), addr_of!({isr_guard_end})).len(), #[cfg(stack_guard)] task_guard: range(addr_of!({task_guard}), addr_of!({task_bottom})) }},"
        );
    }
    text.push_str("] }; }\n/// The interrupt stacks alone, for the fatal path: a table with a task's stack beside them\n/// would name cached memory.\nmacro_rules! isr_stack_addresses { () => { [\n");
    for hart in 0..vectors.harts {
        let Names {
            isr_bottom,
            isr_top,
            ..
        } = Names::of(hart);
        add_line!(text, "range(addr_of!({isr_bottom}), addr_of!({isr_top})),");
    }
    text.push_str("] }; }\n");
    text
}

/// The marks of the guards that the runtime's code watches, for its link to check: of the harts that the image runs,
/// each whose bit is set in `watched`, a stack and its mask.
pub fn watched(vectors: &Vectors, watched: [(Stack, u32); 2]) -> String {
    let mut text = String::new();
    for hart in core::iter::once(vectors.boot_hart).chain(vectors.secondaries()) {
        for (stack, harts) in watched {
            if harts.checked_shr(hart).is_some_and(|harts| harts & 1 == 1) {
                let mark = symbol(hart, Symbol::GuardWatched(stack));
                add_line!(text, "    .global {mark}\n    .set {mark}, 1");
            }
        }
    }
    text
}

/// Exact coverage inventory plus the reviewed, handwritten ABI obligations:
/// the stack analysis's reviews, which the image checks read in memory.
pub fn coverage(vectors: &Vectors, symbols: &LinkSymbols) -> Result<String> {
    let template = include_str!(
        "../../../../soc/espressif/family/contracts/layout/stack-coverage-reviews.toml"
    );
    if !template.contains("symbols = [") {
        return Err("missing assembly coverage symbols".into());
    }
    let entries = entry_symbols(vectors)
        .iter()
        .map(|entry| format!("{entry:?}, "))
        .collect::<String>();
    if !template.contains("\"@secondary-entries\"") {
        return Err("missing secondary entry coverage symbols".into());
    }
    let secondaries = vectors
        .secondaries()
        .flat_map(|hart| {
            [
                Vectors::secondary_entry(hart),
                format!("{}{hart}", symbols.secondary_fault),
                format!("{}{hart}", symbols.secondary_report),
            ]
        })
        .map(|symbol| format!("{symbol:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    // Harts without a secondary have no secondary entries: their review
    // would name no symbol, so it is left out.
    let template = if secondaries.is_empty() {
        without_review(template, "\"@secondary-entries\"")?
    } else {
        template.into()
    };
    // The labels the bootstrap's `text` span defines at its start: its
    // marks and its first bound (the family's `[[sections]]`).
    if !template.contains("\"@bootstrap-text\"") {
        return Err("missing bootstrap text label coverage symbols".into());
    }
    let layout = oer_build_chip_facts::sections::family()?;
    let text = layout
        .sections
        .iter()
        .find(|section| {
            section.image == oer_build_chip_facts::sections::SectionImage::Bootstrap
                && section.id == "text"
        })
        .ok_or("the family's `[[sections]]` have no bootstrap `text` span")?;
    let text_labels = layout
        .link
        .outputs_in(text)
        .flat_map(oer_build_chip_facts::sections::Output::marks)
        .map(|mark| &mark.mark)
        .chain(text.bounds.iter().map(|[start, _]| start))
        .map(|symbol| format!("{symbol:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(format!(
        "{COVERAGE_HEADER}{}",
        template
            .replacen("symbols = [", &format!("symbols = [{entries}"), 1)
            .replacen("\"@secondary-entries\"", &secondaries, 1)
            .replacen("\"@bootstrap-text\"", &text_labels, 1)
    ))
}

/// `template` without the `[[reviewed]]` table whose text holds `marker`.
fn without_review(template: &str, marker: &str) -> Result<String> {
    const TABLE: &str = "[[reviewed]]";
    let at = template
        .find(marker)
        .ok_or_else(|| format!("the reviews have no {marker}"))?;
    let (before, after) = template.split_at(at);
    let start = before
        .rfind(TABLE)
        .ok_or_else(|| format!("{marker} lies in no `{TABLE}`"))?;
    let end = match after.find(TABLE) {
        Some(next) => at
            .checked_add(next)
            .ok_or("the reviews' length overflows")?,
        None => template.len(),
    };
    let kept: [&str; 2] = [
        template.get(..start).unwrap_or_default(),
        template.get(end..).unwrap_or_default(),
    ];
    Ok(kept.concat())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_build_chip_facts::tracked;

    #[test]
    fn the_reviews_of_one_hart_leave_out_the_secondary_entries_review() {
        let (facts, _) = tracked::facts("esp32s31").expect("chip facts");
        let vectors = Vectors::of(&facts).expect("vector geometry");
        let symbols = oer_build_chip_facts::sections::family()
            .expect("the family's sections")
            .link
            .symbols;
        let every = coverage(&vectors, &symbols).expect("the chip's reviews");
        let one = coverage(
            &vectors
                .clone()
                .used_by(1 << vectors.boot_hart)
                .expect("the boot hart alone"),
            &symbols,
        )
        .expect("the reviews of one hart");
        let secondary = Vectors::secondary_entry(1);
        assert!(every.contains(&format!("{secondary:?}")), "{every}");
        assert!(!one.contains(&secondary), "{one}");
        assert!(!one.contains("@secondary-entries"), "{one}");
        assert!(!one.contains("symbols = []"), "{one}");
        // Only the secondary review goes: every other review stays.
        assert_eq!(
            one.matches("[[reviewed]]").count().checked_add(1),
            Some(every.matches("[[reviewed]]").count()),
        );
    }

    #[test]
    fn a_review_is_left_out_from_its_table_to_the_next() {
        let template = "[[reviewed]]\nsymbols = [\"a\"]\n\n\
                        [[reviewed]]\nsymbols = [\"@x\"]\n\n\
                        [[reviewed]]\nsymbols = [\"b\"]\n";
        assert_eq!(
            without_review(template, "\"@x\"").unwrap(),
            "[[reviewed]]\nsymbols = [\"a\"]\n\n\
             [[reviewed]]\nsymbols = [\"b\"]\n",
        );
        assert_eq!(
            without_review(template, "\"b\"").unwrap(),
            "[[reviewed]]\nsymbols = [\"a\"]\n\n\
             [[reviewed]]\nsymbols = [\"@x\"]\n\n",
        );
        assert!(without_review(template, "\"@y\"").is_err());
        assert!(without_review("symbols = [\"@x\"]", "\"@x\"").is_err());
    }

    #[test]
    fn a_guard_is_marked_where_the_hart_runs_and_its_code_watches_it() {
        let (facts, _) = tracked::facts("esp32s31").expect("chip facts");
        let vectors = Vectors::of(&facts).expect("vector geometry");
        let marked = |vectors: &Vectors, isr, task| {
            watched(vectors, [(Stack::Isr, isr), (Stack::Main, task)])
                .lines()
                .filter_map(|line| line.trim().strip_prefix(".global ").map(String::from))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            marked(&vectors, 0b10, 0b01),
            [
                "__runtime_stack_hart0_guard_watched",
                "__runtime_isr_stack_hart1_guard_watched"
            ]
        );
        let one = vectors.used_by(0b1).expect("the boot hart alone");
        assert_eq!(
            marked(&one, u32::MAX, 0),
            ["__runtime_isr_stack_hart0_guard_watched"]
        );
    }

    #[test]
    fn an_optimized_generated_table_can_observe_an_omitted_guard() {
        let (facts, _) = tracked::facts("esp32s31").expect("chip facts");
        let vectors = Vectors::of(&facts).expect("vector geometry");
        let build = tempfile::tempdir().expect("a private compiler fixture");
        let source = build.path().join("guard.rs");
        let output = build.path().join("guard.ll");
        let hart = vectors.boot_hart;
        // Compile the actual generated table with the same optimized zero
        // test the runtime uses. An absolute-symbol address is non-null to
        // LLVM even when the linker assigns zero; that used to fold this
        // function to `false`, preventing boot with an omitted IRQ guard.
        std::fs::write(
            &source,
            format!(
                "{}\nunsafe extern \"C\" {{ stack_markers!(); }}\n\
                 struct HartStacks {{ task: core::ops::Range<usize>, guard: usize }}\n\
                 fn range(start: *const [u8; 0], end: *const [u8; 0]) -> core::ops::Range<usize> {{ start as usize..end as usize }}\n\
                 use core::ptr::addr_of;\n\
                 #[unsafe(no_mangle)] pub fn guard_is_omitted() -> bool {{ stack_addresses!()[{hart}].guard == 0 }}\n",
                symbols(&vectors),
            ),
        )
        .expect("fixture source");
        let compiled = std::process::Command::new("rustc")
            .args([
                "--edition=2024",
                "--crate-type=lib",
                // The runtime's image that places its interrupt guards and paints its stacks.
                "--cfg=isr_stack_guard",
                "--cfg=stack_paint",
                "--emit=llvm-ir",
                "-Copt-level=3",
            ])
            .arg(&source)
            .arg("-o")
            .arg(&output)
            .current_dir(build.path())
            .output()
            .expect("the pinned Rust compiler runs");
        assert!(
            compiled.status.success(),
            "{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
        let ir = std::fs::read_to_string(output).expect("optimized LLVM IR");
        let body = ir
            .split("@guard_is_omitted()")
            .nth(1)
            .and_then(|function| function.split('}').next())
            .expect("the guard-presence function");
        assert!(
            !body.contains("ret i1 false") && !body.contains("ret i1 true"),
            "guard presence must be decided from the linked markers: {body}"
        );
        for marker in [Symbol::Bottom(Stack::Isr), Symbol::IsrGuardEnd] {
            assert!(body.contains(&symbol(hart, marker)));
        }
    }
}
