use super::*;
use crate::interrupts::tests::{partial, stacks};
use object::write::{Object, Relocation, StandardSection, Symbol, SymbolSection};
use object::{Architecture, BinaryFormat, Endianness, RelocationFlags, SymbolFlags, SymbolScope};
use oer_tools_image_stack::Function;

pub(in crate::interrupts) use crate::interrupts::fixture::facts;

fn inventory() -> (InterruptStacks, Analysis) {
    let mut stacks = partial(0);
    let mut level = stacks.harts[0].exception.clone();
    level.level = 1;
    level.bound.reached = BTreeSet::from([0x5000_1000, 0x5000_2000].map(Address::new));
    let mut p2 = level.clone();
    p2.level = 2;
    p2.bound.reached = BTreeSet::from([0x5000_1000].map(Address::new));
    stacks.harts[0].levels = vec![level, p2];
    stacks.harts[0].exception.bound.reached = BTreeSet::from([0x5000_2000].map(Address::new));
    let mut other = stacks.harts[0].clone();
    other.core = 1;
    other.levels.truncate(1);
    other.levels[0].bound.reached = BTreeSet::from([0x5000_1000].map(Address::new));
    other.exception.bound.reached.clear();
    stacks.harts.push(other);
    stacks.contract.interrupts.harts.push(1);
    let mut linked = stacks.allocations[&0].clone();
    linked.guard_bytes = Offset::new(1024);
    stacks.allocations.insert(1, linked);
    stacks
        .contract
        .interrupts
        .irq_stack_guard_bytes
        .insert(1, 1024);
    stacks.names = BTreeMap::from([
        (Address::new(0x5000_1000), "alpha::small".into()),
        (Address::new(0x5000_2000), "beta::large".into()),
    ]);
    stacks.handler_code.cached = vec![Address::new(0x5000_1000), Address::new(0x5000_2000)];
    let analysis = Analysis {
        traps: Default::default(),
        functions: BTreeMap::from([
            (
                Address::new(0x5000_1000),
                facts(Address::new(0x5000_1000), Offset::new(12)),
            ),
            (
                Address::new(0x5000_2000),
                facts(Address::new(0x5000_2000), Offset::new(28)),
            ),
        ]),
        code: Vec::new(),
        summaries: BTreeSet::new(),
    };
    stacks.frames = analysis
        .functions
        .iter()
        .map(|(&address, facts)| (address, facts.frame))
        .collect();
    (stacks, analysis)
}

#[test]
fn shared_cached_functions_count_once_in_the_image_and_once_at_each_level() {
    let (stacks, analysis) = inventory();
    let (functions, levels) = cached_functions(&analysis, &stacks);
    assert_eq!(functions.len(), 2);
    assert_eq!(
        functions
            .iter()
            .map(|function| function.size.get())
            .sum::<u32>(),
        40
    );
    assert_eq!(
        functions
            .iter()
            .map(|function| function.address)
            .collect::<Vec<_>>(),
        [0x5000_2000, 0x5000_1000].map(Address::new)
    );
    assert_eq!(
        levels[&Level {
            hart: 0,
            priority: 1
        }],
        Total {
            functions: 2,
            bytes: 40
        }
    );
    assert_eq!(
        levels[&Level {
            hart: 0,
            priority: 2
        }],
        Total {
            functions: 1,
            bytes: 12
        }
    );
    assert_eq!(
        levels[&Level {
            hart: 0,
            priority: 0
        }],
        Total {
            functions: 1,
            bytes: 28
        }
    );
    assert_eq!(
        levels[&Level {
            hart: 1,
            priority: 1
        }],
        Total {
            functions: 1,
            bytes: 12
        }
    );
    assert_eq!(
        levels[&Level {
            hart: 1,
            priority: 0
        }],
        Total::default()
    );
    assert_eq!(functions[1].levels.len(), 3);
}

fn symbol(
    writer: &mut Object<'_>,
    name: &str,
    address: u64,
    size: u64,
    kind: object::SymbolKind,
) -> object::write::SymbolId {
    writer.add_symbol(Symbol {
        name: name.as_bytes().to_vec(),
        value: address,
        size,
        kind,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Absolute,
        flags: SymbolFlags::None,
    })
}

/// Real retained relocations: two interior references and aliases of one
/// PSRAM object, an SRAM object, and cached data without a sized symbol.
fn data_elf() -> (Vec<u8>, InterruptStacks) {
    let stacks = stacks(Vec::new());
    let mut writer = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = writer.section_id(StandardSection::Text);
    writer.append_section_data(text, &[0; 32], 4);
    let psram = u64::from(stacks.contract.memory.psram.unwrap().origin()) + 0x100;
    let sram = u64::from(stacks.contract.memory.sram.origin()) + 0x100;
    let object = symbol(&mut writer, "table", psram, 24, object::SymbolKind::Data);
    let alias = symbol(
        &mut writer,
        "table_alias",
        psram,
        24,
        object::SymbolKind::Data,
    );
    let local = symbol(&mut writer, "local", sram, 16, object::SymbolKind::Data);
    let unknown = symbol(
        &mut writer,
        "label",
        psram + 0x100,
        0,
        object::SymbolKind::Data,
    );
    for (offset, symbol, addend) in [
        (0, object, 4),
        (4, alias, 12),
        (8, local, 0),
        (12, unknown, 0),
    ] {
        writer
            .add_relocation(
                text,
                Relocation {
                    offset,
                    symbol,
                    addend,
                    flags: RelocationFlags::Elf {
                        r_type: object::elf::R_RISCV_HI20,
                    },
                },
            )
            .unwrap();
    }
    (executable(writer.write().unwrap()), stacks)
}

#[test]
fn psram_data_references_use_the_whole_sized_object_once_and_ignore_sram() {
    let (bytes, stacks) = data_elf();
    let elf = Executable::read(&bytes).unwrap();
    // The fixture's text is empty: no access, every address as made.
    let references = cached_hook_references(
        &elf,
        &[Function {
            address: oer_portable_address_space::Address::new(0),
            size: Offset::new(32),
            names: vec!["handler".into()],
            section: oer_tools_analysis_elf::SectionIndex::new(1),
        }],
        &BTreeSet::from([0].map(Address::new)),
        &stacks.contract.memory,
        &mut |_| Ok(Vec::new()),
    )
    .unwrap();
    assert_eq!(references.len(), 3);
    assert!(
        !references
            .iter()
            .any(|(_, site, _)| *site == Address::new(8))
    );
    let (data, objects) = cached_data(&elf, &references, &stacks);
    assert_eq!(data.len(), 3);
    assert_eq!(objects.len(), 1);
    let object = objects.values().next().unwrap();
    assert_eq!(object.size, 24);
    assert_eq!(
        object.names,
        BTreeSet::from(["table".into(), "table_alias".into()])
    );
    assert_eq!(data[0].object, data[1].object);
    assert!(data[2].object.is_none());
    assert_eq!(
        data[0].target,
        object
            .address
            .checked_add(oer_portable_address_space::Offset::WORD)
            .unwrap()
    );
    assert!(
        cached_hook_references(
            &elf,
            &[],
            &BTreeSet::new(),
            &stacks.contract.memory,
            &mut |_| Ok(Vec::new())
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn cached_code_targets_are_not_counted_as_data() {
    let (bytes, stacks) = data_elf();
    let elf = Executable::read(&bytes).unwrap();
    // The synthetic text section occupies 0..32; the data classifier should
    // reject a code target even when the caller supplied it as a reference.
    let (data, objects) = cached_data(
        &elf,
        &[(Address::new(0), Address::new(4), Address::new(16))],
        &stacks,
    );
    assert!(data.is_empty());
    assert!(objects.is_empty());
}

#[test]
fn sram_is_the_union_of_placed_ranges_below_the_rom_boundary() {
    let region = Region::new(0x1000, 0x800).expect("valid region");
    let ranges = [
        SramRange {
            name: "critical BSS".into(),
            start: Address::new(0x1000),
            end: Address::new(0x1300),
        },
        SramRange {
            name: "IRQ stack inside BSS".into(),
            start: Address::new(0x1100),
            end: Address::new(0x1200),
        },
        SramRange {
            name: "DMA".into(),
            start: Address::new(0x1400),
            end: Address::new(0x1500),
        },
        SramRange {
            name: "ROM above usable SRAM".into(),
            start: Address::new(0x1800),
            end: Address::new(0x2000),
        },
        SramRange {
            name: "empty".into(),
            start: Address::new(0x1300),
            end: Address::new(0x1300),
        },
    ];
    // Physical SRAM is 0x1000 bytes, but its ROM-reserved top half is
    // already outside the contract's usable 0x800: do not subtract it again.
    assert_eq!(union_bytes(region, &ranges), 0x400);
    assert_eq!(
        u64::from(region.length()) - union_bytes(region, &ranges),
        0x400
    );
    let clipped = [SramRange {
        name: "crosses usable end".into(),
        start: Address::new(0x1700),
        end: Address::new(0x1900),
    }];
    assert_eq!(union_bytes(region, &clipped), 0x100);
}

#[test]
fn sram_inventory_reads_placement_symbols_sections_and_the_boundary_source() {
    let profile = Profile::tracked("esp32s31").unwrap();
    let region = profile.facts.memory.as_ref().unwrap().sram;
    let base = u64::from(region.origin());
    let mut writer = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = writer.section_id(StandardSection::Text);
    writer.append_section_data(text, &[0; 32], 4);
    for (name, offset) in [
        ("__runtime_isr_text_start", 0),
        ("__runtime_isr_text_end", 0x100),
        ("__runtime_critical_data_start", 0x100),
        ("__runtime_critical_bss_end", 0x400),
        ("__runtime_isr_stack_hart0_bottom", 0x200),
        ("__runtime_isr_stack_hart0_top", 0x300),
        ("__runtime_dma_data_start", 0x500),
        ("__runtime_dma_bss_end", 0x600),
    ] {
        symbol(
            &mut writer,
            name,
            base + offset,
            0,
            object::SymbolKind::Data,
        );
    }
    let mut bytes = writer.write().unwrap();
    // object::write emits relocatables; give .text an SRAM sh_addr to
    // represent allocated code outside the contract's explicit ranges.
    let index = oer_tools_analysis_elf::Object::read(&bytes)
        .unwrap()
        .contents()
        .section_by_name(".text")
        .unwrap()
        .index;
    let headers = u32::from_le_bytes(bytes[32..36].try_into().unwrap()) as usize;
    let width = u16::from_le_bytes(bytes[46..48].try_into().unwrap()) as usize;
    let at = headers + index.get() * width + 12;
    bytes[at..at + 4].copy_from_slice(&(region.origin() + 0x700).to_le_bytes());
    let bytes = executable(bytes);
    let elf = Executable::read(&bytes).unwrap();
    let sram = Sram::of(&elf, &profile, region).unwrap();
    assert_eq!(sram.placed, 0x520);
    // Stage two owns the whole internal SRAM: everything unplaced is free.
    assert_eq!(sram.free(), u64::from(region.length()) - 0x520);
    assert!(sram.ranges.iter().any(|range| range.name == ".text"));
    assert!(sram.source.contains("chips/esp32s31/facts/chip.toml"));
    assert!(sram.source.contains("[rom] sram"));
}

#[test]
fn summaries_and_full_report_headings_are_stable() {
    let (stacks, analysis) = inventory();
    let (functions, _) = cached_functions(&analysis, &stacks);
    let code = stacks
        .code_placement
        .summary(|address| stacks.name(address));
    let placement = InterruptPlacement {
        functions,
        references: Vec::new(),
        objects: BTreeMap::new(),
        sram: Sram {
            region: Region::new(0x1000, 2048).expect("valid region"),
            source: "ROM top excluded by the contract".into(),
            ranges: Vec::new(),
            placed: 1024,
        },
        code: code.clone(),
        by_region: stacks.code_placement.totals(),
        paths: stacks.code_placement.paths(|address| stacks.name(address)),
    };
    let code_lines = "strict handler code in cached memory: 0 functions, 0 bytes; by level: none\nexecutor task code in PSRAM: 0 functions, 0 bytes; tasks: none\n";
    let data_lines = "cached handler data: 0 references to 0 objects, 0 bytes\nSRAM: usable 2048, placed 1024, free 1024 bytes\n";
    // The stacks' report with the placement adds the data and SRAM lines
    // after the code's, and nothing else.
    let full = stacks
        .part(placement.code(), Some(placement.data()), None)
        .render();
    let original = stacks.render();
    assert_eq!(
        full.replacen(&format!("{code_lines}{data_lines}"), code_lines, 1),
        original
    );
    assert!(original.contains(code_lines));
    let report = placement
        .part(oer_tools_image_report::interrupts::Linked::default())
        .render();
    assert!(report.starts_with(&format!("{code_lines}{data_lines}")));
    let headings: Vec<_> = report
        .split("\n\n")
        .skip(1)
        .map(|section| section.lines().next().unwrap())
        .collect();
    assert_eq!(
        headings,
        [
            "Cached handler functions (size descending)",
            "Cached handler code by crate",
            "Strict handler code by region",
            "Strict cached handler paths",
            "Cached handler data references",
            "Cached handler data objects",
            "Data accounting: 0 references without a sized data symbol; object bytes cover sized objects only. Code targets are excluded. Aliases of the same address and size count once; interior addresses count the whole object. Only static references from resolved handler code are measured.",
            "SRAM accounting",
            "strict code placed by the image linker: 0 functions, 0 bytes",
            "Strict code placed by the image linker (whole input sections)",
            "Strict data placed by the image linker (whole input sections)",
        ]
    );
    assert!(report.contains("beta\t1\t28\nalpha\t1\t12\n"));
    assert!(report.contains("name\taddress\tsize\tlevels\tcrate\tclass\n"));
    assert!(report.contains("\tbeta\tstrict\n"));
    // The measurements add no policy: the same check still gives exactly
    // the same result and warnings after rendering either report.
    let before = stacks.check(super::super::Required::Diagnostic).unwrap();
    assert_eq!(
        stacks.check(super::super::Required::Diagnostic).unwrap(),
        before
    );
}

/// `bytes`, a writer's object at section addresses zero, as the static
/// executable a link of it at zero is (`e_type` `ET_EXEC`).
fn executable(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes[16..18].copy_from_slice(&2u16.to_le_bytes());
    bytes
}

/// An image whose code lies in cached memory, with retained relocations:
/// a hardware handler, an executor's and a level task's strict code each
/// making a cached data address, and the panic hook making a cached code
/// address (a callee passed on) and a cached data address beside it. The
/// placement names `classes`' contexts, each strict over its function.
mod terminal {
    use super::*;
    use crate::interrupts::code::{CodePlacement, ContextCode};
    use crate::interrupts::{Class, ImageCode, Required, terminal_data};

    const HANDLER: u64 = 0;
    const EXECUTOR: u64 = 8;
    const TASK: u64 = 16;
    const HOOK: u64 = 24;
    const CALLEE: u64 = 32;

    struct Fixture {
        bytes: Vec<u8>,
        text: u64,
        data: u64,
    }

    fn fixture() -> Fixture {
        let stacks = stacks(Vec::new());
        let psram = u64::from(stacks.contract.memory.psram.unwrap().origin());
        let text_address = psram + 0x2000;
        let data = psram + 0x100;
        let mut writer = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
        let text = writer.section_id(StandardSection::Text);
        writer.append_section_data(text, &[0; 40], 4);
        let callee = symbol(
            &mut writer,
            "callee",
            text_address + CALLEE,
            8,
            object::SymbolKind::Text,
        );
        let datum = |writer: &mut Object<'_>, name: &str, offset: u64| {
            symbol(writer, name, data + offset, 4, object::SymbolKind::Data)
        };
        let cell = datum(&mut writer, "handler_cell", 0);
        let executor = datum(&mut writer, "executor_cell", 0x10);
        let task = datum(&mut writer, "task_cell", 0x20);
        let constant = datum(&mut writer, "hook_constant", 0x30);
        for (at, symbol) in [
            (HANDLER, cell),
            (EXECUTOR, executor),
            (TASK, task),
            (HOOK, callee),
            (HOOK + 4, constant),
        ] {
            writer
                .add_relocation(
                    text,
                    Relocation {
                        // A linked file's relocation is at its address.
                        offset: text_address + at,
                        symbol,
                        addend: 0,
                        flags: RelocationFlags::Elf {
                            r_type: object::elf::R_RISCV_HI20,
                        },
                    },
                )
                .unwrap();
        }
        let mut bytes = writer.write().unwrap();
        // object::write emits relocatables: give .text its cached address.
        let index = oer_tools_analysis_elf::Object::read(&bytes)
            .unwrap()
            .contents()
            .section_by_name(".text")
            .unwrap()
            .index;
        let headers = u32::from_le_bytes(bytes[32..36].try_into().unwrap()) as usize;
        let width = u16::from_le_bytes(bytes[46..48].try_into().unwrap()) as usize;
        let at = headers + index.get() * width + 12;
        bytes[at..at + 4].copy_from_slice(&u32::try_from(text_address).unwrap().to_le_bytes());
        Fixture {
            bytes: executable(bytes),
            text: text_address,
            data,
        }
    }

    /// The references `terminal_data` gives for the fixture, its contexts
    /// of `classes` (`None` the exception) each strict over the function at
    /// its offset, with the panic hook named `hook`.
    fn references(
        classes: &[(Option<Class>, u64)],
        hook: &str,
    ) -> (Fixture, Vec<crate::interrupts::Reference>) {
        let fixture = fixture();
        let address = |offset: u64| u32::try_from(fixture.text + offset).unwrap();
        let functions: Vec<Function> = [
            (HANDLER, "handler"),
            (EXECUTOR, "executor_poll"),
            (TASK, "level_task"),
            (HOOK, hook),
            (CALLEE, "callee"),
        ]
        .into_iter()
        .map(|(offset, name)| Function {
            address: oer_portable_address_space::Address::new(address(offset)),
            size: Offset::new(8),
            names: vec![name.to_owned()],
            section: oer_tools_analysis_elf::SectionIndex::new(1),
        })
        .collect();
        let analysis = Analysis {
            traps: Default::default(),
            functions: functions
                .iter()
                .map(|function| {
                    let mut facts =
                        crate::interrupts::fixture::facts(function.address, Offset::new(8));
                    facts.function = function.clone();
                    (function.address, facts)
                })
                .collect(),
            code: Vec::new(),
            summaries: BTreeSet::new(),
        };
        let names: crate::stack::Names = functions
            .iter()
            .map(|function| (function.address, function.names[0].clone()))
            .collect();
        let placement = CodePlacement {
            contexts: classes
                .iter()
                .enumerate()
                .map(|(level, &(class, offset))| ContextCode {
                    hart: 0,
                    level: u32::try_from(level).unwrap(),
                    class,
                    strict: BTreeSet::from([address(offset)].map(Address::new)),
                    tasks: BTreeSet::new(),
                    task_roots: BTreeSet::new(),
                    cached_paths: BTreeMap::new(),
                    panics: Vec::new(),
                })
                .collect(),
            ..CodePlacement::default()
        };
        let elf = Executable::read(&fixture.bytes).unwrap();
        let memory = stacks(Vec::new()).contract.memory;
        // The fixture's code is zeros: no access, every address as made.
        let references = terminal_data(
            &ImageCode {
                elf: &elf,
                functions: &functions,
                analysis: &analysis,
                names: &names,
                resolutions: &oer_tools_image_stack::Resolutions::new(),
                memory: &memory,
            },
            &placement,
            &mut |_| Ok(Vec::new()),
        )
        .unwrap();
        (fixture, references)
    }

    #[test]
    fn a_hardware_handler_s_cached_data_is_refused() {
        let (fixture, references) = references(&[(Some(Class::Hardware), HANDLER)], "other");
        let handler = u32::try_from(fixture.text + HANDLER).unwrap();
        assert_eq!(
            references,
            [(
                Address::new(handler),
                Address::new(handler),
                wide(fixture.data)
            )]
        );
        let mut report = stacks(Vec::new());
        report.terminal_data = references;
        for policy in [Required::Product, Required::Diagnostic] {
            let error = report.check(policy).unwrap_err().to_string();
            assert!(error.contains("references cached data"), "{error}");
        }
    }

    #[test]
    fn an_executor_s_or_a_level_task_s_cached_data_is_not_this_gate_s() {
        let (_, references) = references(
            &[
                (Some(Class::Executor), EXECUTOR),
                (Some(Class::LevelTask), TASK),
            ],
            "other",
        );
        assert!(references.is_empty(), "{references:x?}");
    }

    #[test]
    fn the_exception_s_strict_code_is_this_gate_s() {
        let (fixture, references) = references(&[(None, HANDLER)], "other");
        assert_eq!(references.len(), 1);
        assert_eq!(references[0].2, wide(fixture.data));
    }

    #[test]
    fn the_hook_passes_a_code_address_on_but_refuses_the_data_beside_it() {
        let (fixture, references) = references(&[], "oer_platform_panic_hook");
        let hook = u32::try_from(fixture.text + HOOK).unwrap();
        // The callee's address, made at HOOK, is code: not refused.
        assert_eq!(
            references,
            [(
                Address::new(hook),
                Address::new(hook + 4),
                wide(fixture.data + 0x30)
            )]
        );
    }
}

/// An address the `object` writer's 64-bit field holds.
fn wide(address: u64) -> Address<Space> {
    Address::of_field("fixture address", address).unwrap()
}
