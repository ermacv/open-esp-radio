//! Exercise the production SRAM layout with the pinned RISC-V linker. Every
//! input (the product's scripts, compiled in, the object, the fragments,
//! the stacks and the script that includes them) is held in memory, a memfd
//! lld reads by its `/proc/<pid>/fd` path; lld starts at the checkout's
//! root and writes only its output, into a directory of this process's
//! build under `CARGO_TARGET_TMPDIR`. The chip's profile and stack policy
//! are read from the layer files this test compiled in, held in a
//! [`Memory`] tree.
#![expect(
    clippy::panic_in_result_fn,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::unwrap_in_result,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![cfg_attr(
    test,
    expect(
        clippy::cast_possible_truncation,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a test may panic"
)]

use std::{
    path::Path,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

use oer_tools_os_durable::Memory;

use oer_tools_image_checks::linker::hot;

use object::{
    Architecture, BinaryFormat, Endianness, Object as _, ObjectSection as _, ObjectSymbol as _,
    SectionKind, SymbolFlags, SymbolKind, SymbolScope,
    write::{Object, Symbol, SymbolSection},
};

mod build;

use build::{Build, OnFailure, held};

fn link(harts: u32, allocations: &[u32], origin: u32) -> Result<Vec<u8>, String> {
    link_with_stack(harts, allocations, origin, 196608)
}

fn link_with_stack(
    harts: u32,
    allocations: &[u32],
    origin: u32,
    stack: u32,
) -> Result<Vec<u8>, String> {
    let guards: Vec<_> = (0..harts)
        .map(|hart| if hart == 0 { 4096 } else { 1024 })
        .collect();
    let tasks: Vec<_> = allocations
        .iter()
        .map(|&bytes| if bytes == 0 { 0 } else { stack })
        .collect();
    link_stacks(allocations, &tasks, &guards, origin)
}

fn link_stacks(
    allocations: &[u32],
    tasks: &[u32],
    guards: &[u32],
    origin: u32,
) -> Result<Vec<u8>, String> {
    link_guarded(
        allocations,
        tasks,
        guards,
        &vec![0; allocations.len()],
        origin,
    )
}

/// [`link_stacks`] with the task stacks' guards `task_guards`.
fn link_guarded(
    allocations: &[u32],
    tasks: &[u32],
    guards: &[u32],
    task_guards: &[u32],
    origin: u32,
) -> Result<Vec<u8>, String> {
    let harts = allocations.len() as u32;
    assert_eq!(tasks.len(), allocations.len());
    assert_eq!(guards.len(), allocations.len());
    // ORDERING: the counter only names the links' builds apart; nothing
    // else is read through it.
    static LINKS: AtomicUsize = AtomicUsize::new(0);
    let build = Build::new(
        &format!("isr-stack-layout-{}", LINKS.fetch_add(1, Ordering::Relaxed)),
        OnFailure::Remove,
    );
    let directory = build.case("link");
    let (facts, _) = oer_chips_family_facts::tracked::facts("esp32s31").unwrap();
    let mut vectors = oer_chips_family_facts::Vectors::of(&facts).unwrap();
    vectors.harts = harts;
    vectors.boot_hart = 0;
    let stacks = held(
        "stacks",
        oer_chips_family_render::stacks::linker(&vectors).as_bytes(),
    );
    let strict = held("strict-text", b"");
    let strict_rodata = held("strict-rodata", b"");
    let strict_data = held("strict-data", b"");
    let strict_bss = held("strict-bss", b"");
    let window = held("dma-window", b"");
    // The image takes hot level 1: the fixture's level-2 function stays
    // with ordinary code.
    let hot = held(
        "hot-text",
        hot::fragment(Some(hot::Level::try_from(1).unwrap())).as_bytes(),
    );
    // The product's sections, each fragment it includes by name held here.
    let mut sections =
        include_str!("../../../../chips/family/platform/layout/linker/runtime/sections.x")
            .to_owned();
    for (fragment, held) in [
        ("strict-text.x", &strict),
        ("strict-rodata.x", &strict_rodata),
        ("strict-data.x", &strict_data),
        ("strict-bss.x", &strict_bss),
        (hot::FRAGMENT, &hot),
        ("dma-window.x", &window),
    ] {
        let include = format!("INCLUDE {fragment}\n");
        assert_eq!(sections.matches(&include).count(), 1, "{fragment}");
        sections = sections.replace(&include, &format!("INCLUDE \"{}\"\n", held.1));
    }
    let sections = held("sections", sections.as_bytes());
    let memory = held(
        "memory",
        include_str!("../../../../chips/family/platform/layout/linker/runtime/memory.x").as_bytes(),
    );
    let script = held(
        "link",
        format!(
            "ENTRY(_runtime_start)\nINCLUDE \"{}\"\nINCLUDE \"{}\"\nINCLUDE \"{}\"\n",
            memory.1, sections.1, stacks.1
        )
        .as_bytes(),
    );

    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = object.add_section(Vec::new(), b".text._start".to_vec(), SectionKind::Text);
    object.append_section_data(text, &0x00008067_u32.to_le_bytes(), 4); // ret
    object.add_symbol(Symbol {
        name: b"_runtime_start".to_vec(),
        value: 0,
        size: 4,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(text),
        flags: SymbolFlags::None,
    });
    for (section, symbol) in [
        (&b".hot.1.text.fixture::taken"[..], &b"taken"[..]),
        (b".hot.2.text.fixture::not_taken", b"not_taken"),
    ] {
        let hot = object.add_section(Vec::new(), section.to_vec(), SectionKind::Text);
        object.append_section_data(hot, &0x00008067_u32.to_le_bytes(), 4);
        object.add_symbol(Symbol {
            name: symbol.to_vec(),
            value: 0,
            size: 4,
            kind: SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(hot),
            flags: SymbolFlags::None,
        });
    }
    let isr = object.add_section(Vec::new(), b".isr.text".to_vec(), SectionKind::Text);
    object.append_section_data(isr, &0x00008067_u32.to_le_bytes(), 4);
    let bss = object.add_section(
        Vec::new(),
        b".critical.bss".to_vec(),
        SectionKind::UninitializedData,
    );
    object.append_section_bss(bss, 64, 4);
    let fixture = held("fixture", &object.write().unwrap());
    let output = directory.join("runtime.elf");

    let mut command = Command::new(
        oer_tools_repository_toolchain::lld(oer_tools_os_process::Parent::test_owner()).unwrap(),
    );
    command
        .current_dir(build::root())
        .args(["-T", &script.1, &fixture.1, "-o"])
        .arg(&output);
    for (name, value) in [
        ("SRAM_ORIGIN", origin),
        ("SRAM_LENGTH", 0x100000),
        ("RETAINED_ORIGIN", 0x2e000000),
        ("RETAINED_LENGTH", 0x8000),
        ("RETAINED_RESERVED_TAIL", 24),
        ("BOOT_STAGE_WORD", 0x2e007fe4),
        ("RUNTIME_PSRAM_ORIGIN", 0x50010000),
        ("RUNTIME_PSRAM_LENGTH", 0x400000),
        ("STAGE_TWO_MAGIC", 0x32475453),
        ("STAGE_TWO_ABI_VERSION", 2),
        ("STAGE_TWO_HEADER_BYTES", 48),
        ("HART_COUNT", harts),
        ("MMU_PAGE_BYTES", 0x10000),
        ("ENTRY_LOOP_STEP_BYTES", 4),
        ("VECTOR_TABLE_ALIGNMENT_BYTES", 256),
    ] {
        command.arg(format!("--defsym={name}={value}"));
    }
    for (hart, (((irq, task), guard), task_guard)) in allocations
        .iter()
        .zip(tasks)
        .zip(guards)
        .zip(task_guards)
        .enumerate()
    {
        for (name, value) in [
            (format!("ISR_STACK_HART{hart}_BYTES"), irq),
            (format!("STACK_HART{hart}_BYTES"), task),
            (format!("__runtime_isr_stack_hart{hart}_guard_bytes"), guard),
            (
                format!("__runtime_stack_hart{hart}_guard_bytes"),
                task_guard,
            ),
        ] {
            command.arg(format!("--defsym={name}={value}"));
        }
    }
    let result = command.output().unwrap();
    if result.status.success() {
        Ok(std::fs::read(&output).unwrap())
    } else {
        Err(String::from_utf8(result.stderr).unwrap())
    }
}

#[test]
fn exact_noload_stacks_precede_isr_code_and_leave_only_state_in_critical_bss() {
    let origin = 0x20000000;
    for harts in [1, 3, 7] {
        for allocation in [32768, 65536] {
            let bytes = link(harts, &vec![allocation; harts as usize], origin).unwrap();
            let elf = object::File::parse(&*bytes).unwrap();
            let address = |name: &str| elf.symbol_by_name(name).unwrap().address();
            let stacks = elf.section_by_name(".isr.stack").unwrap();
            assert_eq!(stacks.kind(), SectionKind::UninitializedData);
            assert!(stacks.file_range().is_none());
            assert_eq!(stacks.address(), u64::from(origin));
            assert_eq!(stacks.size(), u64::from(harts * allocation));
            for hart in 0..harts {
                let bottom = address(&format!("__runtime_isr_stack_hart{hart}_bottom"));
                let top = address(&format!("__runtime_isr_stack_hart{hart}_top"));
                assert_eq!(bottom, u64::from(origin + hart * allocation));
                assert_eq!(top - bottom, u64::from(allocation));
                assert_eq!(bottom % if hart == 0 { 4096 } else { 1024 }, 0);
            }
            assert_eq!(
                elf.section_by_name(".isr.text").unwrap().address(),
                stacks.address() + stacks.size()
            );
            assert_eq!(elf.section_by_name(".critical.bss").unwrap().size(), 64);
        }
    }
}

#[test]
fn the_hot_levels_an_image_takes_load_in_sram_and_the_others_with_ordinary_code() {
    let bytes = link(1, &[32768], 0x20000000).unwrap();
    let elf = object::File::parse(&*bytes).unwrap();
    let address = |name: &str| elf.symbol_by_name(name).unwrap().address();
    let section = |name: &str| elf.section_by_name(name).unwrap();
    let level = section(".hot.1.text");
    assert_eq!(address("taken"), level.address());
    assert!(address("__runtime_hot_text_start") <= level.address());
    assert_eq!(
        address("__runtime_hot_text_end"),
        level.address() + level.size()
    );
    let text = section(".text");
    assert!((text.address()..text.address() + text.size()).contains(&address("not_taken")));
    assert!(elf.section_by_name(".hot.2.text").is_none());
    // One copy at start: the levels load at the hot code's offset (the
    // script asserts it), so the load image is as long as the code.
    assert_eq!(
        address("__runtime_hot_text_load_end") - address("__runtime_hot_text_load_start"),
        address("__runtime_hot_text_end") - address("__runtime_hot_text_start")
    );
}

#[test]
fn refuses_an_unaligned_hart_zero_bottom() {
    let error = link(1, &[32768], 0x20000040).unwrap_err();
    assert!(
        error.contains("hart 0 IRQ stack bottom must be guard aligned"),
        "{error}"
    );
}

#[test]
fn checks_hart_one_alignment_only_when_it_exists() {
    // The first stack fits its contract, but its nonstandard length puts
    // the second bottom 16 bytes beyond its guard's alignment.
    let error = link(3, &[32768 + 16; 3], 0x20000000).unwrap_err();
    assert!(
        error.contains("hart 1 IRQ stack bottom must be guard aligned"),
        "{error}"
    );
    link(1, &[32768 + 16], 0x20000000).unwrap();
}

#[test]
fn per_hart_allocations_keep_both_guard_bottoms_aligned_without_growing_other_state() {
    // The checkout's layer files, compiled in.
    let tree = Memory::new();
    let root = Path::new("/checkout");
    for (path, text) in oer_chips_family_facts::tracked::FILES {
        tree.put(&root.join(path), text.as_bytes()).unwrap();
    }
    for chip in ["esp32s31"] {
        let base = oer_tools_chip_profile::Profile::load(&tree, root, chip).unwrap();
        let harts = base.facts.interrupts.as_ref().unwrap().harts.clone();
        // The image's profile: every hart declared, the policy's guards placed.
        let policy = oer_tools_chip_profile::policy::StackPolicy::load(
            &tree,
            &root.join(base.stack_policy()),
        )
        .unwrap()
        .for_image(&harts)
        .unwrap();
        let margin = policy.stack_margin_percent().unwrap();
        let profile = policy.runtime_profile(&base).unwrap();
        let contract = profile.facts.interrupts.clone().unwrap();
        let mut sizes = vec![0; contract.harts.len()];
        for &hart in &contract.harts {
            let bound = if hart == 0 { 16192 } else { 1008 };
            let usable = oer_chips_family_facts::isr_stack_with_margin(bound, margin).unwrap();
            sizes[hart as usize] = contract.isr_stack_allocation(hart, usable).unwrap().bytes;
        }
        let bytes = link(
            contract.harts.len() as u32,
            &sizes,
            profile.facts.memory.as_ref().unwrap().sram.origin(),
        )
        .unwrap();
        let elf = oer_tools_analysis_elf::Executable::read(&bytes).unwrap();
        for &hart in &contract.harts {
            let bottom = elf
                .address(&format!("__runtime_isr_stack_hart{hart}_bottom"))
                .unwrap();
            let top = elf
                .address(&format!("__runtime_isr_stack_hart{hart}_top"))
                .unwrap();
            assert_eq!(bottom % u64::from(contract.isr_stack_guard_bytes[&hart]), 0);
            assert_eq!(top - bottom, u64::from(sizes[hart as usize]));
        }
        let object = object::File::parse(&*bytes).unwrap();
        let stacks = object.section_by_name(".isr.stack").unwrap();
        let code = object.section_by_name(".isr.text").unwrap();
        assert_eq!(code.address() % 256, 0);
        assert!(code.address() - (stacks.address() + stacks.size()) <= 255);
        assert_eq!(object.section_by_name(".critical.bss").unwrap().size(), 64);
        assert_eq!(
            object.section_by_name(".isr.stack").unwrap().size(),
            sizes.iter().map(|&x| u64::from(x)).sum::<u64>()
        );
    }
}

#[test]
fn a_stack_sized_from_its_bound_is_an_exact_range_below_bss() {
    for stack in [17264, 196608] {
        let bytes = link_with_stack(1, &[32768], 0x20000000, stack).unwrap();
        let elf = object::File::parse(&*bytes).unwrap();
        let address = |name: &str| elf.symbol_by_name(name).unwrap().address();
        let bottom = address(&format!("__runtime_stack_hart{}_bottom", 0));
        let top = address(&format!("__runtime_stack_hart{}_top", 0));
        assert_eq!(top - bottom, u64::from(stack));
        assert_eq!(bottom % 64, 0);
        assert!(elf.section_by_name(".bss").unwrap().address() >= top);
        assert!(elf.symbol_by_name("__bootstrap_stack_bottom").is_none());
    }
}

#[test]
fn a_placed_task_guard_lies_below_the_stack_aligned_to_its_size_and_a_declined_one_takes_nothing() {
    for (task_guard, task) in [(1024, 14720), (4096, 3312), (0, 14720)] {
        let bytes = link_guarded(&[32768], &[task], &[4096], &[task_guard], 0x20000000).unwrap();
        let elf = object::File::parse(&*bytes).unwrap();
        let address = |name: &str| elf.symbol_by_name(name).unwrap().address();
        let guard = address("__runtime_stack_hart0_guard_start");
        let bottom = address("__runtime_stack_hart0_bottom");
        let top = address("__runtime_stack_hart0_top");
        assert_eq!(bottom - guard, u64::from(task_guard), "{task_guard}");
        assert_eq!(top - bottom, u64::from(task), "{task_guard}");
        assert_eq!(guard % u64::from(task_guard.max(64)), 0, "{task_guard}");
        assert!(elf.section_by_name(".bss").unwrap().address() >= top);
    }
}

#[test]
fn a_second_hart_s_task_guard_is_aligned_after_the_first_hart_s_stack() {
    // Hart 0's stack ends on no 1024-byte boundary: hart 1's guard must be
    // moved up to one.
    let bytes = link_guarded(
        &[32768, 8192],
        &[14720, 2192],
        &[4096, 1024],
        &[1024, 1024],
        0x20000000,
    )
    .unwrap();
    let elf = object::File::parse(&*bytes).unwrap();
    let address = |name: &str| elf.symbol_by_name(name).unwrap().address();
    assert_ne!(address("__runtime_stack_hart0_top") % 1024, 0);
    let guard = address("__runtime_stack_hart1_guard_start");
    assert_eq!(guard % 1024, 0);
    assert_eq!(address("__runtime_stack_hart1_bottom") - guard, 1024);
    assert!(guard >= address("__runtime_stack_hart0_top"));
}

#[test]
fn nonadjacent_unused_harts_reserve_zero_bytes_with_heterogeneous_guards() {
    let irq = [32768, 0, 8192, 0, 0, 4096, 0];
    let task = [17264, 0, 8192, 0, 0, 16384, 0];
    let guards = [4096, 1024, 2048, 8192, 256, 1024, 4096];
    let bytes = link_stacks(&irq, &task, &guards, 0x20000000).unwrap();
    let elf = object::File::parse(&*bytes).unwrap();
    let address = |name: &str| elf.symbol_by_name(name).unwrap().address();
    assert_eq!(
        elf.section_by_name(".isr.stack").unwrap().size(),
        irq.iter().map(|&n| u64::from(n)).sum::<u64>()
    );
    let mut previous_irq_top = 0;
    let mut previous_task_top = 0;
    for (hart, ((irq, task), guard)) in irq.iter().zip(task).zip(guards).enumerate() {
        for (stack, bytes, previous) in [
            ("isr_", *irq, &mut previous_irq_top),
            ("", task, &mut previous_task_top),
        ] {
            let bottom = address(&format!("__runtime_{stack}stack_hart{hart}_bottom"));
            let top = address(&format!("__runtime_{stack}stack_hart{hart}_top"));
            assert_eq!(top - bottom, u64::from(bytes));
            assert!(bottom >= *previous);
            if bytes == 0 {
                assert_eq!(bottom, *previous);
            }
            if stack == "isr_" && bytes > 0 {
                assert_eq!(bottom % u64::from(guard), 0);
            }
            *previous = top;
        }
    }
    assert!(elf.section_by_name(".bss").unwrap().address() >= previous_task_top);
}

#[test]
fn task_irq_disagreement_and_out_of_memory_allocations_are_rejected() {
    assert!(
        link_stacks(
            &[32768, 0, 8192],
            &[16384, 4096, 8192],
            &[4096, 1024, 2048],
            0x20000000
        )
        .unwrap_err()
        .contains("task and IRQ use must agree")
    );
    assert!(
        link_stacks(&[32768], &[0], &[4096], 0x20000000)
            .unwrap_err()
            .contains("boot hart needs both stacks")
    );
    assert!(link_stacks(&[32768], &[0x400000], &[4096], 0x20000000).is_err());
}

#[test]
fn an_omitted_guard_links_without_dividing_by_zero_or_reserving_guard_storage() -> Result<(), String>
{
    let bytes = link_stacks(&[32768, 0], &[196608, 0], &[0, 1024], 0x20000000)?;
    let elf = object::File::parse(&*bytes).map_err(|error| error.to_string())?;
    assert_eq!(
        elf.symbol_by_name("__runtime_isr_stack_hart0_guard_bytes")
            .ok_or("missing guard size")?
            .address(),
        0
    );
    assert_eq!(
        elf.section_by_name(".isr.stack")
            .ok_or("missing stacks")?
            .size(),
        32768
    );
    Ok(())
}
