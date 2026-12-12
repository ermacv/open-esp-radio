//! Per-hart stack placement, symbol tables and exact assembly coverage.

use super::{Result, String, Vec, Vectors, entry_symbols, format};
use crate::TaskStacks;

impl Vectors {
    /// Linker output sections and assertions, indexed by the complete geometry.
    /// Unused stacks have equal markers and contribute no alignment padding.
    pub fn stack_linker(&self) -> String {
        let mut text = String::from(
            "/* Generated from the chip hart geometry. */\nSECTIONS {\n.irq_stacks ORIGIN(INTERNAL_LOW) (NOLOAD) : {\n",
        );
        for hart in 0..self.harts {
            add_line!(
                text,
                "__runtime_cpu{hart}_irq_stack_bottom = ABSOLUTE(.);\n__runtime_cpu{hart}_irq_stack_guard_end = ABSOLUTE(. + __runtime_cpu{hart}_irq_stack_guard_bytes);\n. += IRQ_STACK_HART{hart}_BYTES;\n__runtime_cpu{hart}_irq_stack_top = ABSOLUTE(.);"
            );
        }
        // The task stacks lie in the region the chip's `[memory] task-stacks`
        // names; the runtime's `.bss` starts after what the generated part
        // put in PSRAM.
        let (section, after, region, insert, bss_after) = match self.task_stacks {
            TaskStacks::Psram => (
                ".psram.task_stacks",
                "__runtime_psram_noinit_end",
                "PSRAM_RUNTIME",
                "BEFORE .bss",
                "__runtime_task_stacks_end",
            ),
            TaskStacks::Sram => (
                ".sram.task_stacks",
                "ADDR(.dma.bss) + SIZEOF(.dma.bss)",
                "INTERNAL_LOW",
                "AFTER .dma.bss",
                "__runtime_psram_noinit_end",
            ),
        };
        add!(
            text,
            "}} > INTERNAL_LOW\n}} INSERT BEFORE .isr.text;\nSECTIONS {{\n{section} ALIGN({after}, 64) (NOLOAD) : {{\n"
        );
        for hart in 0..self.harts {
            add_line!(
                text,
                ". = TASK_STACK_HART{hart}_BYTES > 0 ? ALIGN(MAX(64, __runtime_cpu{hart}_task_stack_guard_bytes)) : .;\n__runtime_cpu{hart}_task_stack_guard = ABSOLUTE(.);\n. += TASK_STACK_HART{hart}_BYTES > 0 ? __runtime_cpu{hart}_task_stack_guard_bytes : 0;\n__runtime_cpu{hart}_task_stack_bottom = ABSOLUTE(.);\n. += TASK_STACK_HART{hart}_BYTES;\n__runtime_cpu{hart}_task_stack_top = ABSOLUTE(.);"
            );
        }
        add!(
            text,
            ". = ALIGN(64);\n__runtime_task_stacks_end = ABSOLUTE(.);\n}} > {region}\n}} INSERT {insert};\n__runtime_bss_after = {bss_after};\n"
        );
        for hart in 0..self.harts {
            for (kind, input, region) in [("irq", "IRQ", "INTERNAL_LOW"), ("task", "TASK", region)]
            {
                let bottom = format!("__runtime_cpu{hart}_{kind}_stack_bottom");
                let top = format!("__runtime_cpu{hart}_{kind}_stack_top");
                add_line!(
                    text,
                    "ASSERT({top} - {bottom} == {input}_STACK_HART{hart}_BYTES, \"hart {hart} exact {kind} stack allocation\")\nASSERT({bottom} >= ORIGIN({region}) && {top} <= ORIGIN({region}) + LENGTH({region}), \"hart {hart} {kind} stack outside memory\")\nASSERT(({input}_STACK_HART{hart}_BYTES % 16) == 0, \"hart {hart} {kind} stack alignment\")"
                );
            }
            add_line!(
                text,
                "ASSERT(IRQ_STACK_HART{hart}_BYTES == 0 || __runtime_cpu{hart}_irq_stack_guard_bytes == 0 ? 1 : (IRQ_STACK_HART{hart}_BYTES > __runtime_cpu{hart}_irq_stack_guard_bytes && (__runtime_cpu{hart}_irq_stack_bottom % __runtime_cpu{hart}_irq_stack_guard_bytes) == 0), \"hart {hart} IRQ stack bottom must be guard aligned with usable storage\")"
            );
            // The task stack's guard lies below its bottom, aligned to its
            // size for the trigger's NAPOT match, in the same region.
            add_line!(
                text,
                "ASSERT(TASK_STACK_HART{hart}_BYTES == 0 || __runtime_cpu{hart}_task_stack_guard_bytes == 0 ? 1 : ((__runtime_cpu{hart}_task_stack_guard % __runtime_cpu{hart}_task_stack_guard_bytes) == 0 && __runtime_cpu{hart}_task_stack_guard >= ORIGIN({region})), \"hart {hart} task stack guard must be aligned to its size in its region\")"
            );
            // The trap entry tells the interrupt stack from the task stack
            // by an unsigned comparison of the two stack pointers.
            add_line!(
                text,
                "ASSERT(__runtime_cpu{hart}_irq_stack_top < __runtime_cpu{hart}_task_stack_bottom, \"hart {hart}'s interrupt stack must lie below its task stack\")"
            );
            if hart != self.boot_hart {
                add_line!(
                    text,
                    "ASSERT((TASK_STACK_HART{hart}_BYTES == 0) == (IRQ_STACK_HART{hart}_BYTES == 0), \"hart {hart} task and IRQ use must agree\")"
                );
            }
        }
        // The harts this image uses: those with a task stack. The stage-two
        // header carries the mask to the bootstrap, which opens their buses.
        text.push_str("__runtime_used_harts = 0");
        for hart in 0..self.harts {
            add!(
                text,
                " | (TASK_STACK_HART{hart}_BYTES > 0 ? {} : 0)",
                1_u64 << hart
            );
        }
        text.push_str(";\n");
        // A secondary hart's generated entry lies in `.isr.text`: its address,
        // the hart's boot word, keeps bit 31 clear, so the ROM takes its
        // `main` path. The image gate rejects a linked entry of an unused hart.
        for hart in self.secondaries() {
            add_line!(
                text,
                "ASSERT((__runtime_isr_end & 0x80000000) == 0, \"hart {hart}'s entry in .isr.text takes the ROM main path: boot word bit 31 clear\")"
            );
        }
        let boot = self.boot_hart;
        add_line!(
            text,
            "ASSERT((__runtime_used_harts & {}) != 0, \"the boot hart is used\")",
            1_u64.checked_shl(boot).unwrap_or(0)
        );
        add_line!(
            text,
            "ASSERT(HART_COUNT == {}, \"stack geometry disagrees with facts\")\nASSERT(TASK_STACK_HART{boot}_BYTES > 0 && IRQ_STACK_HART{boot}_BYTES > 0, \"boot hart needs both stacks\")",
            self.harts
        );
        text
    }

    /// Macros expanding inside the runtime's existing extern block and into
    /// an array of addresses. No additional unsafe declaration is emitted.
    /// Guard sizes use two SRAM markers: a Rust static's address cannot
    /// represent the absolute zero used for an omitted guard.
    pub fn stack_symbols(&self) -> String {
        let mut text = String::from(
            "// Generated from the chip hart geometry.\nmacro_rules! stack_markers { () => {\n",
        );
        for hart in 0..self.harts {
            for suffix in [
                "irq_stack_bottom",
                "irq_stack_top",
                "irq_stack_guard_end",
                "task_stack_guard",
                "task_stack_bottom",
                "task_stack_top",
            ] {
                add_line!(text, "safe static __runtime_cpu{hart}_{suffix}: [u8; 0];");
            }
        }
        text.push_str("}; }\nmacro_rules! stack_addresses { () => { [\n");
        for hart in 0..self.harts {
            add_line!(
                text,
                "HartStacks {{ irq: range(addr_of!(__runtime_cpu{hart}_irq_stack_bottom), addr_of!(__runtime_cpu{hart}_irq_stack_top)), task: range(addr_of!(__runtime_cpu{hart}_task_stack_bottom), addr_of!(__runtime_cpu{hart}_task_stack_top)), #[cfg(irq_stack_guard)] guard: range(addr_of!(__runtime_cpu{hart}_irq_stack_bottom), addr_of!(__runtime_cpu{hart}_irq_stack_guard_end)).len(), #[cfg(task_stack_guard)] task_guard: range(addr_of!(__runtime_cpu{hart}_task_stack_guard), addr_of!(__runtime_cpu{hart}_task_stack_bottom)) }},"
            );
        }
        text.push_str("] }; }\n");
        text
    }

    /// Exact coverage inventory plus the reviewed, handwritten ABI obligations.
    pub fn stack_coverage(&self) -> Result<String> {
        let template = include_str!("../../../platform/layout/stack-coverage-reviews.toml");
        if !template.contains("symbols = [") {
            return Err("missing assembly coverage symbols".into());
        }
        let entries = entry_symbols(self)
            .iter()
            .map(|entry| format!("{entry:?}, "))
            .collect::<String>();
        if !template.contains("\"@secondary-entries\"") {
            return Err("missing secondary entry coverage symbols".into());
        }
        let secondaries = self
            .secondaries()
            .flat_map(|hart| {
                [
                    Self::secondary_entry(hart),
                    format!("_runtime_secondary_fault_h{hart}"),
                    format!("_runtime_secondary_report_h{hart}"),
                ]
            })
            .map(|symbol| format!("{symbol:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        Ok(format!(
            "# Generated by oer-chips-family-facts; edit stack-coverage-reviews.toml and chip facts.\n{}",
            template
                .replacen("symbols = [", &format!("symbols = [{entries}"), 1)
                .replacen("\"@secondary-entries\"", &secondaries, 1)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generate::tracked;

    #[test]
    fn an_optimized_generated_table_can_observe_an_omitted_guard() {
        let (facts, _) = tracked("esp32s31").expect("chip facts");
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
                 struct HartStacks {{ irq: core::ops::Range<usize>, task: core::ops::Range<usize>, guard: usize }}\n\
                 fn range(start: *const [u8; 0], end: *const [u8; 0]) -> core::ops::Range<usize> {{ start as usize..end as usize }}\n\
                 use core::ptr::addr_of;\n\
                 #[unsafe(no_mangle)] pub fn guard_is_omitted() -> bool {{ stack_addresses!()[{hart}].guard == 0 }}\n",
                vectors.stack_symbols(),
            ),
        )
        .expect("fixture source");
        let compiled = std::process::Command::new("rustc")
            .args([
                "--edition=2024",
                "--crate-type=lib",
                // The runtime's image that places its interrupt guards.
                "--cfg=irq_stack_guard",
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
        for marker in ["irq_stack_bottom", "irq_stack_guard_end"] {
            assert!(body.contains(&format!("__runtime_cpu{hart}_{marker}")));
        }
    }
}
