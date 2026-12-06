use super::*;
use crate::tests::{every_pc_debug, fixture, ledger, typed_debug, with_facts};
use crate::{Analysis, StorageEvidence, UnknownUse};
use oer_tools_analysis_elf::rv32::{self, Role};
use oer_tools_analysis_riscv_model::{ErrorCode, UnknownCallBehavior};
use oer_tools_analysis_riscv_program::facts::ImageFacts;

fn named(analysis: &Analysis, name: &str) -> u32 {
    analysis
        .functions
        .values()
        .find(|facts| {
            facts.function.names.iter().any(|symbol| {
                let symbol = oer_tools_analysis_elf::demangle(symbol);
                symbol == name || symbol.ends_with(&format!("::{name}"))
            })
        })
        .unwrap()
        .function
        .address
}

fn with_audit(
    elf: &[u8],
    check: impl FnOnce(&ImageFacts<'_>, &Analysis, &FunctionPointerAudit<'_, '_>) -> Result<()>,
) {
    with_audit_of(elf, &typed_debug(elf).1, check);
}

fn with_audit_of(
    elf: &[u8],
    types: &TypeFacts,
    check: impl FnOnce(&ImageFacts<'_>, &Analysis, &FunctionPointerAudit<'_, '_>) -> Result<()>,
) {
    with_facts(elf, |image| {
        let mut keep = ledger();
        let analysis = crate::analyze(
            image,
            &[],
            &[],
            &UnknownCallBehavior,
            &mut keep,
            &mut || Ok(()),
        )?;
        let audit = audit_function_addresses(image, &analysis, types, &mut keep, &mut || Ok(()))?;
        check(image, &analysis, &audit)
    })
    .unwrap();
}

fn assert_global(analysis: &Analysis, audit: &FunctionPointerAudit<'_, '_>, candidate: bool) {
    let global = function_pointer_resolutions(audit, &mut ledger(), &mut || Ok(())).unwrap();
    let site = |name| {
        analysis.functions[&named(analysis, name)]
            .transfers
            .iter()
            .find(|t| t.target.is_none())
            .unwrap()
            .site
    };
    let global = global.get(site("global")).expect("global field");
    assert_eq!(
        global.targets.contains(&named(analysis, "different")),
        candidate
    );
}

#[test]
fn a_pc_relative_address_reaches_a_typed_word_store() {
    let elf = fixture("pcrel-program");
    with_audit(&elf, |image, analysis, audit| {
        let function = named(analysis, "different");
        let pair = audit
            .pc_relative_uses()
            .iter()
            .find(|p| p.functions.contains(&function))
            .expect("function pair");
        assert_eq!(pair.target, Some(function));
        let high = &image.address_uses()[pair.high.unwrap()];
        let low = &image.address_uses()[pair.low];
        assert_eq!(high.role, Role::PcRelativeHigh);
        assert_eq!(low.role, Role::PcRelativeLow);
        assert_ne!(
            low.symbol.as_ref().unwrap().address,
            function.into(),
            "low still names the AUIPC label"
        );
        let uses = audit
            .uses()
            .find(|(entry, _)| *entry == function)
            .unwrap()
            .1;
        for index in [pair.low, pair.high.unwrap()] {
            let proof = uses.iter().find(|u| u.index == index).unwrap();
            assert!(
                matches!(proof.evidence, StorageEvidence::Typed(_)),
                "{proof:?}"
            );
            assert_eq!(proof.stores.len(), 1);
            assert!(proof.barrier.is_none());
        }
        assert_global(analysis, audit, false);
        Ok(())
    });
}

/// Everything the audit and the resolver answer, in one comparable form.
fn answers(audit: &FunctionPointerAudit<'_, '_>) -> String {
    let global = function_pointer_resolutions(audit, &mut ledger(), &mut || Ok(())).unwrap();
    format!(
        "{:?}\n{:?}\n{global:?}",
        audit.uses().collect::<Vec<_>>(),
        audit.pc_relative_uses()
    )
}

#[test]
fn a_store_through_a_moved_base_keeps_the_location_of_its_alias() {
    // The store goes through `t1`, a copy of the storage's base.
    let elf = fixture("pcrel-moved-base");
    let (_, types) = typed_debug(&elf);
    let mut filtered = String::new();
    with_audit_of(&elf, &types, |_, analysis, audit| {
        let function = named(analysis, "different");
        let uses = audit
            .uses()
            .find(|(entry, _)| *entry == function)
            .unwrap()
            .1;
        let store = uses
            .iter()
            .find_map(|use_| match use_.evidence {
                StorageEvidence::Typed(_) => use_.stores.first().copied(),
                StorageEvidence::Unknown(_) => None,
            })
            .expect("a typed store through the moved base");
        assert_eq!(store.base, 6, "the store's base is t1");
        // DWARF names the storage parameter's own register, never t1: the
        // field comes from the alias's location at the store's PC.
        let debug = types.locations.as_ref().unwrap();
        assert!(
            !debug
                .registers
                .get(&6)
                .into_iter()
                .flatten()
                .any(|location| { location.start <= store.site && store.site < location.end })
        );
        filtered = answers(audit);
        Ok(())
    });
    let (_, every) = every_pc_debug(&elf);
    with_audit_of(&elf, &every, |_, _, audit| {
        assert_eq!(answers(audit), filtered);
        Ok(())
    });
}

struct PairBytes {
    high: usize,
    low: usize,
    high_word: usize,
    low_word: usize,
    high_site: u32,
    label: usize,
    symbols: usize,
    target: u32,
    section: usize,
    spare: usize,
    foreign_section: usize,
}

fn pair_bytes(elf: &[u8]) -> PairBytes {
    let file = oer_tools_analysis_elf::Elf::parse(elf).unwrap();
    let function = file.symbols().find(|s| s.name == "different").unwrap();
    let (section, high) = file
        .sections()
        .find_map(|s| {
            file.relocations(s.index)
                .ok()?
                .find(|r| {
                    r.r_type == rv32::R_RISCV_PCREL_HI20.0
                        && r.target == oer_tools_analysis_elf::Target::Symbol(function.index)
                })
                .map(|r| (s, r))
        })
        .unwrap();
    let low = file
        .relocations(section.index)
        .unwrap()
        .find(|r| {
            r.r_type == rv32::R_RISCV_PCREL_LO12_I.0
                && match r.target {
                    oer_tools_analysis_elf::Target::Symbol(index) => {
                        file.symbol_at(index).unwrap().address == high.at
                    }
                    _ => false,
                }
        })
        .unwrap();
    let rela = file
        .sections()
        .find(|s| {
            s.kind == oer_tools_analysis_elf::SectionKind::Rela
                && s.relocates == Some(section.index)
        })
        .unwrap();
    let offset = |r: &oer_tools_analysis_elf::Relocation| {
        rela.file_offset as usize
            + 12 * rela
                .data
                .chunks_exact(12)
                .position(|entry| {
                    u32::from_le_bytes(entry[..4].try_into().unwrap()) == r.at as u32
                        && (u32::from_le_bytes(entry[4..8].try_into().unwrap()) & 255) == r.r_type
                })
                .unwrap()
    };
    let spare = rela
        .data
        .chunks_exact(12)
        .position(|entry| {
            rv32::transfers(u32::from_le_bytes(entry[4..8].try_into().unwrap()) & 255)
        })
        .unwrap();
    let label = if let oer_tools_analysis_elf::Target::Symbol(index) = low.target {
        Some(index)
    } else {
        None
    }
    .expect("low label symbol");
    PairBytes {
        high: offset(&high),
        low: offset(&low),
        high_word: section.file_offset as usize + (high.at - section.address) as usize,
        low_word: section.file_offset as usize + (low.at - section.address) as usize,
        high_site: high.at as u32,
        label,
        symbols: file
            .section(file.symbol_table_section().unwrap())
            .unwrap()
            .file_offset as usize,
        target: function.address as u32,
        section: section.index,
        spare: rela.file_offset as usize + spare * 12,
        foreign_section: file
            .sections()
            .find(|s| s.allocated && !s.executable && s.index != section.index)
            .unwrap()
            .index,
    }
}

fn set_u32(elf: &mut [u8], at: usize, value: u32) {
    elf[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn get_u32(elf: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(elf[at..at + 4].try_into().unwrap())
}

fn set_materialized_target(elf: &mut [u8], p: &PairBytes, target: u32) {
    let delta = target.wrapping_sub(p.high_site);
    let upper = delta.wrapping_add(0x800) & 0xffff_f000;
    let lower = delta.wrapping_sub(upper);
    let high = get_u32(elf, p.high_word);
    let low = get_u32(elf, p.low_word);
    set_u32(elf, p.high_word, (high & 0xfff) | upper);
    set_u32(elf, p.low_word, (low & 0x000f_ffff) | (lower << 20));
}

fn assert_barrier(elf: &[u8], reason: UnknownUse) {
    with_audit(elf, |_, analysis, audit| {
        let function = named(analysis, "different");
        let uses = audit
            .uses()
            .find(|(entry, _)| *entry == function)
            .unwrap()
            .1;
        assert!(
            uses.iter()
                .any(|u| matches!(u.evidence, StorageEvidence::Unknown(found) if found == reason)),
            "{uses:?}"
        );
        assert!(
            uses.iter()
                .any(|u| matches!(u.evidence, StorageEvidence::Typed(_))),
            "known static storage must remain alongside the unknown use"
        );
        assert_global(analysis, audit, true);
        Ok(())
    });
}

#[test]
fn label_identity_pairs_nonadjacent_uses_even_with_equal_symbol_names() {
    // A second pair, of `OTHER`, between the first pair's two halves.
    let mut elf = fixture("pcrel-label-identity");
    let p = pair_bytes(&elf);
    let other_label = {
        let file = oer_tools_analysis_elf::Elf::parse(&elf).unwrap();
        file.relocations(p.section)
            .unwrap()
            .filter(|r| r.r_type == rv32::R_RISCV_PCREL_LO12_I.0)
            .find_map(|r| match r.target {
                oer_tools_analysis_elf::Target::Symbol(index) if index != p.label => Some(index),
                _ => None,
            })
            .unwrap()
    };
    let name = get_u32(&elf, p.symbols + p.label * 16);
    set_u32(&mut elf, p.symbols + other_label * 16, name);
    with_audit(&elf, |image, analysis, audit| {
        let function = named(analysis, "different");
        let p = audit
            .pc_relative_uses()
            .iter()
            .find(|p| p.functions.contains(&function))
            .unwrap();
        assert!(
            p.low > p.high.unwrap() + 1,
            "there must be intervening relocation observations"
        );
        assert!(
            image.address_uses()[p.low].relocation.at
                > image.address_uses()[p.high.unwrap()].relocation.at + 4
        );
        assert_eq!(p.target, Some(function));
        assert_global(analysis, audit, false);
        Ok(())
    });
}

#[test]
fn absent_ambiguous_wrong_and_cross_section_pairs_never_use_the_label_as_a_callback() {
    let original = fixture("pcrel-program");
    let p = pair_bytes(&original);
    for variant in 0..5 {
        let mut elf = original.clone();
        match variant {
            0 => elf[p.high + 4] = rv32::R_RISCV_NONE.0 as u8,
            1 => {
                let copy = elf[p.high..p.high + 12].to_vec();
                elf[p.spare..p.spare + 12].copy_from_slice(&copy);
            }
            2 => {
                let file = oer_tools_analysis_elf::Elf::parse(&elf).unwrap();
                let wrong = file
                    .symbols()
                    .find(|s| s.name == "different")
                    .unwrap()
                    .index;
                set_u32(
                    &mut elf,
                    p.low + 4,
                    (wrong as u32) << 8 | rv32::R_RISCV_PCREL_LO12_I.0,
                );
            }
            3 => {
                // Same numeric AUIPC address, but a label in another section.
                elf[p.symbols + p.label * 16 + 14..p.symbols + p.label * 16 + 16]
                    .copy_from_slice(&(p.foreign_section as u16).to_le_bytes());
            }
            _ => set_u32(&mut elf, p.low + 8, 4),
        }
        with_audit(&elf, |_, analysis, audit| {
            assert!(
                audit
                    .pc_relative_uses()
                    .iter()
                    .any(|p| p.unknown == Some(UnknownUse::InvalidPcRelativePair)),
                "variant {variant}"
            );
            let owner = named(analysis, "install");
            assert!(
                audit.uses().all(|(function, _)| function != owner),
                "an AUIPC label is not an address use of its containing function"
            );
            assert_global(analysis, audit, true);
            Ok(())
        });
    }
}

#[test]
fn overwritten_upper_values_and_incoming_bypass_paths_remain_unknown() {
    // `t0` cleared between the pair's halves.
    assert_barrier(&fixture("pcrel-overwritten"), UnknownUse::RegisterClobbered);
    // A branch around the upper half to the lower half, or to the store.
    for name in ["pcrel-bypass-low", "pcrel-bypass-store"] {
        assert_barrier(&fixture(name), UnknownUse::IncomingPath);
    }
}

#[test]
fn wrong_base_registers_do_not_inherit_a_correctly_normalized_pair() {
    let mut elf = fixture("pcrel-program");
    let p = pair_bytes(&elf);
    let low = get_u32(&elf, p.low_word);
    set_u32(&mut elf, p.low_word, (low & !(31 << 15)) | (6 << 15));
    assert_barrier(&elf, UnknownUse::UnsupportedMaterialization);
}

#[test]
fn addends_and_interior_symbols_keep_the_original_function_possible() {
    let original = fixture("pcrel-program");
    let p = pair_bytes(&original);
    let mut addend = original.clone();
    set_u32(&mut addend, p.high + 8, 2);
    set_materialized_target(&mut addend, &p, p.target + 2);
    assert_barrier(&addend, UnknownUse::NonExactAddress);
    let mut interior = original;
    let (index, section) = {
        let file = oer_tools_analysis_elf::Elf::parse(&interior).unwrap();
        let index = file
            .symbols()
            .find(|s| {
                s.size == 0
                    && s.kind == oer_tools_analysis_elf::SymbolKind::Unknown
                    && s.section
                        .is_some_and(|i| !file.section(i).unwrap().allocated)
            })
            .unwrap()
            .index;
        (
            index,
            file.symbols()
                .find(|s| s.name == "different")
                .unwrap()
                .section
                .unwrap(),
        )
    };
    set_u32(&mut interior, p.symbols + index * 16 + 4, p.target + 2);
    interior[p.symbols + index * 16 + 14..p.symbols + index * 16 + 16]
        .copy_from_slice(&(section as u16).to_le_bytes());
    set_u32(
        &mut interior,
        p.high + 4,
        (index as u32) << 8 | rv32::R_RISCV_PCREL_HI20.0,
    );
    set_materialized_target(&mut interior, &p, p.target + 2);
    assert_barrier(&interior, UnknownUse::NonExactAddress);
}

#[test]
fn an_unknown_store_or_another_unknown_use_blocks_both_resolvers_exclusion() {
    // The store misses the storage's slot by 4 bytes.
    assert_barrier(&fixture("pcrel-unknown-store"), UnknownUse::UnknownWrite);
    // The function's address is also used as a number.
    with_audit(&fixture("pcrel-another-use"), |_, analysis, audit| {
        let function = named(analysis, "different");
        let p = audit
            .pc_relative_uses()
            .iter()
            .find(|p| p.functions.contains(&function))
            .unwrap();
        let uses = audit
            .uses()
            .find(|(entry, _)| *entry == function)
            .unwrap()
            .1;
        assert!(
            uses.iter()
                .any(|u| u.index == p.low && matches!(u.evidence, StorageEvidence::Typed(_)))
        );
        assert!(
            uses.iter()
                .any(|u| matches!(u.evidence, StorageEvidence::Unknown(_)))
        );
        assert_global(analysis, audit, true);
        Ok(())
    });
}

#[test]
fn equal_numeric_addresses_in_distinct_elfs_cannot_share_pair_or_type_facts() {
    let first = fixture("pcrel-program");
    // The same program with another marker value.
    let second = fixture("pcrel-marker-8");
    assert_eq!(pair_bytes(&first).high_site, pair_bytes(&second).high_site);
    let (_, types) = typed_debug(&first);
    with_facts(&second, |image| {
        let analysis = crate::analyze(
            image,
            &[],
            &[],
            &UnknownCallBehavior,
            &mut ledger(),
            &mut || Ok(()),
        )?;
        let error =
            audit_function_addresses(image, &analysis, &types, &mut ledger(), &mut || Ok(()))
                .err()
                .expect("foreign ELF");
        assert_eq!(error.code, ErrorCode::Incompatible);
        Ok(())
    })
    .unwrap();
    with_audit(&second, |_, analysis, audit| {
        assert_global(analysis, audit, false);
        Ok(())
    });
}

#[test]
fn normalization_alone_does_not_prove_other_lowering_forms_or_dead_values() {
    // The lower half is a store, not an `addi`.
    assert_barrier(
        &fixture("pcrel-store-low"),
        UnknownUse::UnsupportedMaterialization,
    );
    // The materialized address is never stored.
    assert_barrier(&fixture("pcrel-dead-value"), UnknownUse::NoStorage);
}

#[test]
fn normalization_and_proof_temporary_storage_obey_resource_limits() {
    let elf = fixture("pcrel-program");
    let (_, types) = typed_debug(&elf);
    with_facts(&elf, |image| {
        let analysis = crate::analyze(
            image,
            &[],
            &[],
            &UnknownCallBehavior,
            &mut ledger(),
            &mut || Ok(()),
        )?;
        let memory = oer_tools_analysis_riscv_model::WorkingMemory::new(1 << 24)?;
        let mut total = 0;
        {
            let mut keep = oer_tools_analysis_riscv_model::Ledger::new(&memory, &mut || Ok(()))?;
            let audit = audit_function_addresses(image, &analysis, &types, &mut keep, &mut || {
                total += 1;
                Ok(())
            })?;
            assert!(!audit.pc_relative_uses().is_empty());
        }
        assert_eq!(memory.used(), 0);
        for stop in [1, total / 3, total * 2 / 3, total] {
            let mut checkpoints = 0;
            {
                let mut keep =
                    oer_tools_analysis_riscv_model::Ledger::new(&memory, &mut || Ok(()))?;
                let error =
                    audit_function_addresses(image, &analysis, &types, &mut keep, &mut || {
                        checkpoints += 1;
                        if checkpoints == stop {
                            Err(oer_tools_analysis_riscv_model::Error::new(
                                ErrorCode::ResourceLimited,
                                "cancelled",
                            ))
                        } else {
                            Ok(())
                        }
                    })
                    .err()
                    .expect("cancelled audit");
                assert_eq!(error.code, ErrorCode::ResourceLimited);
            }
            assert_eq!(memory.used(), 0);
        }
        let tiny = oer_tools_analysis_riscv_model::WorkingMemory::new(1)?;
        {
            let mut keep = oer_tools_analysis_riscv_model::Ledger::new(&tiny, &mut || Ok(()))?;
            let error =
                audit_function_addresses(image, &analysis, &types, &mut keep, &mut || Ok(()))
                    .err()
                    .expect("memory limit");
            assert_eq!(error.code, ErrorCode::ResourceLimited);
        }
        assert_eq!(tiny.used(), 0);
        Ok(())
    })
    .unwrap();
}
