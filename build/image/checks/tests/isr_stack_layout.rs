//! Exercise the production SRAM layout with the pinned RISC-V linker. Every
//! input (the chip's scripts, rendered from its facts as `cargo registers
//! generate` renders them, the image's and the link's parts and the object)
//! is held in memory, a memfd
//! lld reads by its `/proc/<pid>/fd` path; lld starts at the checkout's
//! root and writes only its output, into a directory of this process's
//! build under `CARGO_TARGET_TMPDIR`. The chip's profile and stack policy
//! are read from the layer files this test compiled in, held in a
//! [`Memory`] tree.

use std::{
    path::Path,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

use oer_build_chip_render::parts::Purpose;
use oer_host_os_files::Memory;

use object::{
    Architecture, BinaryFormat, Endianness, Object as _, ObjectSection as _, ObjectSymbol as _,
    SectionKind, SymbolFlags, SymbolKind, SymbolScope,
    write::{Object, Symbol, SymbolSection},
};

#[expect(dead_code, reason = "this test uses the parts it needs")]
mod build;

use build::{Build, OnFailure, hart_stacks, held, runtime_link};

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
        (Purpose::Image, &[]),
        origin,
    )
}

/// [`link_stacks`] with the task stacks' guards `task_guards`, of a runtime whose code watches the guards that
/// `watched` marks.
fn link_guarded(
    allocations: &[u32],
    tasks: &[u32],
    guards: &[u32],
    task_guards: &[u32],
    (purpose, watched): (Purpose, &[&str]),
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
    let (mut facts, _) = oer_build_chip_facts::tracked::facts("esp32s31").unwrap();
    let memory = facts.memory.as_mut().unwrap();
    memory.sram = oer_build_chip_facts::Region::new(origin, memory.sram.length()).unwrap();
    let data = oer_build_chip_render::parts::LinkData {
        purpose,
        stacks: (0..harts)
            .map(|hart| {
                let at = |values: &[u32]| values.get(hart as usize).copied().unwrap();
                hart_stacks(
                    hart,
                    at(allocations),
                    at(tasks),
                    at(guards),
                    at(task_guards),
                )
            })
            .collect(),
        strict: oer_build_chip_render::parts::Strict::default(),
    };
    // The image takes hot level 1: the fixture's level-2 function stays
    // with ordinary code.
    let script = runtime_link(&facts, harts, 1, &data);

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
    for mark in watched {
        object.add_symbol(Symbol {
            name: mark.as_bytes().to_vec(),
            // On the boundary that an exception's entry is asked to lie on.
            value: 0x80,
            size: 0,
            kind: SymbolKind::Data,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Absolute,
            flags: SymbolFlags::None,
        });
    }
    let trap = object.add_section(Vec::new(), b".text.trap".to_vec(), SectionKind::Text);
    let alignment = facts.interrupts.as_ref().unwrap().mtvec_alignment_bytes;
    let at = object.append_section_data(trap, &0x00008067_u32.to_le_bytes(), alignment.into());
    object.add_symbol(Symbol {
        name: b"_start_trap".to_vec(),
        value: at,
        size: 4,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(trap),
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
        oer_build_repository_toolchain::lld(oer_host_os_process::Parent::test_owner()).unwrap(),
    );
    command
        .current_dir(build::root())
        .args(["-T", &script.entry, &fixture.1, "-o"])
        .arg(&output);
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
    // Of the ordinary code the marks hold that function alone, and the report finds both.
    let read = oer_analysis_elf::Executable::read(&bytes).unwrap();
    let left = [oer_build_image_checks::sections::hot_left(&read).unwrap()];
    let at = |name: &str| {
        oer_portable_values_address_space::Address::of_field("a function", address(name)).unwrap()
    };
    let within = |name: &str| oer_build_image_checks::sections::within(&left, at(name));
    assert!(within("not_taken"));
    assert!(!within("taken") && !within("_runtime_start"));
    let of = |name: &str| oer_build_image_checks::sections::hot_section_of(&read, at(name));
    assert_eq!(of("taken").as_deref(), Some(".hot.1.text"));
    assert_eq!(of("not_taken"), None);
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

/// The root of a hart that is started takes its stacks without a look at them, so an image that has the root has both.
#[test]
fn a_hart_that_is_started_without_its_stacks_is_refused() {
    const ROOT: &str = "_runtime_secondary_fault_h1";
    let linked = |purpose, interrupt, task| {
        link_guarded(
            &[32768, interrupt],
            &[65536, task],
            &[4096, 1024],
            &[0, 0],
            (purpose, &[ROOT]),
            0x2000_0000,
        )
    };
    linked(Purpose::Image, 8192, 4096).unwrap();
    linked(Purpose::Analysis, 0, 0).unwrap();
    let error = linked(Purpose::Image, 0, 0).unwrap_err();
    assert!(error.contains("hart 1 is started by this image"), "{error}");
}

/// The runtime's code writes a trigger for a guard without a look at it, so its link has one that a trigger can watch.
#[test]
fn a_watched_guard_that_no_trigger_can_watch_is_refused() {
    const ISR: &str = "__runtime_isr_stack_hart0_guard_watched";
    const TASK: &str = "__runtime_stack_hart0_guard_watched";
    // Aligned to 48 octets too, so that a guard of them lies as it asks and is refused for its size.
    const ORIGIN: u32 = 48 * 0x00aa_aab0;
    let linked = |origin, isr, task, watched: &[&str]| {
        let watched = (Purpose::Image, watched);
        link_guarded(&[32768], &[65536], &[isr], &[task], watched, origin)
    };
    linked(0x2000_0000, 4096, 256, &[ISR, TASK]).unwrap();
    linked(0x2000_0000, 0, 0, &[]).unwrap();
    linked(ORIGIN, 48, 256, &[]).unwrap();
    // The link that the analysis alone reads has no guard yet.
    let analysis = (Purpose::Analysis, &[ISR, TASK][..]);
    link_guarded(&[32768], &[65536], &[0], &[0], analysis, 0x2000_0000).unwrap();
    for (isr, task, watched, kind) in [
        (0, 256, ISR, "interrupt"),
        (48, 256, ISR, "interrupt"),
        (4096, 0, TASK, "task"),
    ] {
        let origin = if isr == 48 { ORIGIN } else { 0x2000_0000 };
        let error = linked(origin, isr, task, &[watched]).unwrap_err();
        assert!(
            error.contains(&format!("hart 0's watched {kind} stack guard")),
            "{isr} {task}: {error}"
        );
    }
}

#[test]
fn per_hart_allocations_keep_both_guard_bottoms_aligned_without_growing_other_state() {
    // The checkout's layer files, compiled in.
    let tree = Memory::new();
    let root = Path::new("/checkout");
    for (path, text) in oer_build_chip_facts::tracked::FILES {
        tree.put(&root.join(path), text.as_bytes()).unwrap();
    }
    for chip in ["esp32s31"] {
        let base = oer_build_chip_profile::Profile::load(&tree, root, chip).unwrap();
        let harts = base.facts.interrupts.as_ref().unwrap().harts.clone();
        // The image's profile: every hart declared, the policy's guards placed.
        let policy = oer_build_chip_profile::policy::StackPolicy::load(
            &tree,
            &root.join(base.stack_policy()),
        )
        .unwrap()
        .for_image(
            &harts
                .iter()
                .map(|&hart| oer_build_chip_profile::image_harts::ImageHart::plain(hart))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let profile = policy.runtime_profile(&base).unwrap();
        let contract = profile.facts.interrupts.clone().unwrap();
        let mut sizes = vec![0; contract.harts.len()];
        for &hart in &contract.harts {
            let bound = if hart == 0 { 16192 } else { 1008 };
            let margin = policy
                .margin_percent(hart, oer_build_chip_facts::stacks::Stack::Isr)
                .unwrap();
            let usable = oer_build_chip_facts::isr_stack_with_margin(bound, margin).unwrap();
            sizes[hart as usize] = contract.isr_stack_allocation(hart, usable).unwrap().bytes;
        }
        let bytes = link(
            contract.harts.len() as u32,
            &sizes,
            profile.facts.memory.as_ref().unwrap().sram.origin(),
        )
        .unwrap();
        let elf = oer_analysis_elf::Executable::read(&bytes).unwrap();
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
        // The vector table (`mtvt`) begins the code, on its facts' alignment.
        let (layout, _) = oer_build_chip_render::StagedLayout::tracked(chip).unwrap();
        let alignment = u64::from(layout.alignments.vector_table_bytes);
        assert_eq!(code.address() % alignment, 0);
        assert!(code.address() - (stacks.address() + stacks.size()) < alignment);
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
        assert_eq!(bottom % 16, 0);
        assert!(elf.section_by_name(".bss").unwrap().address() >= top);
        assert!(elf.symbol_by_name("__bootstrap_stack_bottom").is_none());
    }
}

#[test]
fn a_placed_task_guard_lies_below_the_stack_aligned_to_its_size_and_a_declined_one_takes_nothing() {
    for (task_guard, task) in [(1024, 14720), (4096, 3312), (0, 14720)] {
        let bytes = link_guarded(
            &[32768],
            &[task],
            &[4096],
            &[task_guard],
            (Purpose::Image, &[]),
            0x20000000,
        )
        .unwrap();
        let elf = object::File::parse(&*bytes).unwrap();
        let address = |name: &str| elf.symbol_by_name(name).unwrap().address();
        let guard = address("__runtime_stack_hart0_guard_start");
        let bottom = address("__runtime_stack_hart0_bottom");
        let top = address("__runtime_stack_hart0_top");
        assert_eq!(bottom - guard, u64::from(task_guard), "{task_guard}");
        assert_eq!(top - bottom, u64::from(task), "{task_guard}");
        assert_eq!(guard % u64::from(task_guard.max(16)), 0, "{task_guard}");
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
        (Purpose::Image, &[]),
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
    assert!(link_stacks(&[32768], &[0x1000000], &[4096], 0x20000000).is_err());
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
