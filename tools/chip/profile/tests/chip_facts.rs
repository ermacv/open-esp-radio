#![cfg_attr(
    test,
    expect(
        clippy::cast_possible_truncation,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a test may panic"
)]
//! The chip facts that two sources state: each pair is held equal by value,
//! so the one that changes alone fails here.
//!
//! The sources are a chip's resolved facts (`oer-tools-chip-facts`: its
//! layers from the ISA to the board), its `LAYOUT` (generated from those
//! facts and the chip's stack policy; the linker scripts and the bootstrap
//! read it; its bootstrap SRAM is the vendor SDK's second stage's,
//! `oer-tools-vendor-boot-chain`), and the stage-two header and the zeroed sections of
//! `oer-chips-family-platform-layout`.

use std::{collections::BTreeSet, mem::offset_of};

use oer_chips_family_platform_layout::{
    Layout, Region as LayoutRegion,
    stage_two::{self, Header},
    zeroed::RUNTIME_ZEROED_REGIONS,
};
use oer_tools_chip_facts::{Facts, HeaderWord, Region, RegionName, Widths};
use oer_tools_chip_profile::Profile;
use oer_tools_vendor_boot_chain::second_stage::{self, SecondStage};

const CHIPS: [(&str, Layout); 1] = [("esp32s31", oer_chips_esp32s31_platform_layout::LAYOUT)];

fn profile(id: &str) -> Facts {
    Profile::tracked(id).unwrap().facts
}

fn stage(id: &str) -> SecondStage {
    oer_tools_vendor_boot_chain::tracked::second_stage(id)
        .unwrap()
        .0
}

fn region(region: LayoutRegion) -> Region {
    Region::new(region.origin(), region.length()).expect("valid layout region")
}

/// What differs between a chip's `chip.toml [memory]`, `[placement]` and
/// `[interrupts]`, with the bootstrap SRAM its second stage leaves, and its
/// `LAYOUT`.
fn memory_mismatches(profile: &Facts, stage: &SecondStage, layout: &Layout) -> Vec<String> {
    let mut found = Vec::new();
    let mut check = |name: &str, toml: Option<Region>, layout: Region| {
        if toml != Some(layout) {
            found.push(format!("{name}: chip.toml {toml:x?}, LAYOUT {layout:x?}"));
        }
    };
    let memory = profile.memory.as_ref().expect("a staged chip has [memory]");
    check("sram", Some(memory.sram), region(layout.sram));
    check(
        "bootstrap-sram",
        second_stage::bootstrap_sram(memory, profile.rom.as_ref(), stage).ok(),
        region(layout.bootstrap_sram),
    );
    check(
        "flash-xip",
        Some(memory.flash_xip),
        region(layout.flash_xip),
    );
    check("psram", memory.psram, region(layout.psram));
    check(
        "runtime-psram",
        memory.runtime_psram,
        region(layout.runtime_psram),
    );
    check("retained", memory.retained, region(layout.retained));
    let probe = profile
        .staged
        .as_ref()
        .map(|staged| staged.bootstrap_psram_bytes);
    if probe != Some(layout.bootstrap_psram_bytes) {
        found.push(format!(
            "bootstrap PSRAM page: facts {probe:x?}, LAYOUT {:#x}",
            layout.bootstrap_psram_bytes
        ));
    }

    let placement = profile
        .placement
        .as_ref()
        .expect("a staged chip has [placement]");
    // A task stack is sized at link time, in the region the facts name.
    let memory = profile.memory.as_ref().expect("a staged chip has [memory]");
    let stacks = memory
        .region(memory.stacks.region())
        .expect("the task stacks' region is mapped");
    if stacks != region(layout.stacks) {
        found.push(format!(
            "task stacks: facts {stacks:x?}, LAYOUT {:x?}",
            layout.stacks
        ));
    }
    for (index, rule) in placement
        .range
        .iter()
        .filter(|rule| rule.range[0].ends_with("_stack_bottom"))
        .enumerate()
    {
        if rule.bytes.is_some() || rule.region != memory.stacks.region() {
            found.push(format!("task stack rule {index}: {rule:?}"));
        }
    }

    let interrupts = profile
        .interrupts
        .as_ref()
        .expect("a staged chip has [interrupts]");
    // An interrupt stack is sized at link time: SRAM, no size fixed.
    for hart in &interrupts.harts {
        let names = [
            format!("__runtime_isr_stack_hart{hart}_bottom"),
            format!("__runtime_isr_stack_hart{hart}_top"),
        ];
        let rule = placement.range.iter().find(|rule| rule.range == names);
        if rule.is_none_or(|rule| rule.region != RegionName::Sram || rule.bytes.is_some()) {
            found.push(format!(
                "irq stack of hart {hart}: chip.toml [placement] {rule:?}, not SRAM sized at link time"
            ));
        }
    }
    found
}

#[test]
fn memory_map_is_the_layout() {
    for (id, layout) in CHIPS {
        assert_eq!(
            memory_mismatches(&profile(id), &stage(id), &layout),
            Vec::<String>::new(),
            "{id}"
        );
    }
}

#[test]
fn a_changed_memory_fact_on_either_side_is_reported() {
    for (id, layout) in CHIPS {
        let base = profile(id);
        let base_stage = stage(id);
        let moved = |mutate: &dyn Fn(&mut Facts)| {
            let mut profile = base.clone();
            mutate(&mut profile);
            memory_mismatches(&profile, &base_stage, &layout)
        };
        assert!(
            moved(&|p| {
                let r = &mut p.memory.as_mut().unwrap().sram;
                *r = Region::new(r.origin(), r.length() + 16).unwrap();
            })
            .len()
                == 1
        );
        let mut shorter = base_stage.clone();
        shorter.memory.as_mut().unwrap().application_sram_end -= 16;
        assert!(memory_mismatches(&base, &shorter, &layout).len() == 1);
        assert!(
            moved(&|p| {
                let r = &mut p.memory.as_mut().unwrap().flash_xip;
                *r = Region::new(r.origin() + 16, r.length()).unwrap();
            })
            .len()
                == 1
        );
        assert!(
            !moved(&|p| {
                let r = p.memory.as_mut().unwrap().psram.as_mut().unwrap();
                *r = Region::new(r.origin(), r.length() + 16).unwrap();
            })
            .is_empty()
        );
        assert!(moved(&|p| p.memory.as_mut().unwrap().runtime_psram = None).len() == 1);
        assert!(moved(&|p| p.memory.as_mut().unwrap().retained = None).len() == 1);
        assert!(moved(&|p| p.staged.as_mut().unwrap().bootstrap_psram_bytes += 4).len() == 1);

        let mut other = layout;
        other.sram = LayoutRegion::new(layout.sram.origin(), layout.sram.length() + 16)
            .expect("region fits");
        other.stacks = other.sram;
        assert!(
            memory_mismatches(&base, &base_stage, &other).len() >= 2,
            "{id}"
        );
    }
}

/// What differs between `[staged]` and the code that states the same facts.
fn staged_mismatches(profile: &Facts) -> Vec<String> {
    let mut found = Vec::new();
    let staged = profile.staged.as_ref().expect("a staged chip has [staged]");

    let code: BTreeSet<&str> = RUNTIME_ZEROED_REGIONS
        .iter()
        .flat_map(|region| region.inputs.iter().copied())
        .collect();
    let toml: BTreeSet<&str> = staged.zeroed_inputs.iter().map(String::as_str).collect();
    if code != toml {
        found.push(format!(
            "zeroed inputs: only in chip.toml {:?}, only in zeroed.rs {:?}",
            toml.difference(&code).collect::<Vec<_>>(),
            code.difference(&toml).collect::<Vec<_>>()
        ));
    }

    let header = &staged.stage_two;
    for (name, toml, code) in [
        ("magic", header.magic, stage_two::MAGIC),
        ("abi-version", header.abi_version, stage_two::ABI_VERSION),
        (
            "header-bytes",
            header.header_bytes,
            stage_two::HEADER_BYTES as u32,
        ),
    ] {
        if toml != code {
            found.push(format!(
                "stage-two {name}: chip.toml {toml:#x}, stage_two.rs {code:#x}"
            ));
        }
    }
    // Every word at the place the facts' order gives it, and the CRC where
    // the bootstrap computes it.
    for (word, code) in [
        (HeaderWord::Magic, offset_of!(Header, magic)),
        (HeaderWord::AbiVersion, offset_of!(Header, abi_version)),
        (HeaderWord::ImageStart, offset_of!(Header, load_address)),
        (HeaderWord::Entry, offset_of!(Header, entry)),
        (HeaderWord::PayloadEnd, offset_of!(Header, payload_end)),
        (HeaderWord::BssStart, offset_of!(Header, bss_start)),
        (HeaderWord::BssEnd, offset_of!(Header, bss_end)),
        (HeaderWord::HeaderSize, offset_of!(Header, header_size)),
        (HeaderWord::TextStart, offset_of!(Header, text_start)),
        (HeaderWord::TextEnd, offset_of!(Header, text_end)),
        (HeaderWord::UsedHarts, offset_of!(Header, harts)),
        (HeaderWord::PayloadCrc32, offset_of!(Header, payload_crc32)),
    ] {
        let toml = header
            .words
            .iter()
            .position(|stated| *stated == word)
            .and_then(|index| index.checked_mul(Widths::WORD_BYTES as usize));
        if toml != Some(code) {
            found.push(format!(
                "stage-two {word:?}: the facts' words {toml:?}, stage_two.rs {code:#x}"
            ));
        }
    }
    if header.crc_offset as usize != stage_two::CRC_OFFSET {
        found.push(format!(
            "stage-two CRC: the facts {:#x}, stage_two.rs {:#x}",
            header.crc_offset,
            stage_two::CRC_OFFSET
        ));
    }
    found
}

#[test]
fn staged_boot_contract_is_the_code() {
    for (id, _) in CHIPS {
        assert_eq!(
            staged_mismatches(&profile(id)),
            Vec::<String>::new(),
            "{id}"
        );
    }
}

#[test]
fn a_changed_staged_fact_on_either_side_is_reported() {
    let base = profile("esp32s31");
    let changed = |mutate: &dyn Fn(&mut Facts)| {
        let mut profile = base.clone();
        mutate(&mut profile);
        staged_mismatches(&profile)
    };
    assert_eq!(
        changed(&|p| p
            .staged
            .as_mut()
            .unwrap()
            .zeroed_inputs
            .pop()
            .map(drop)
            .unwrap())
        .len(),
        1
    );
    assert_eq!(
        changed(&|p| p
            .staged
            .as_mut()
            .unwrap()
            .zeroed_inputs
            .push(".extra.bss".into()))
        .len(),
        1
    );
    assert_eq!(
        changed(&|p| p.staged.as_mut().unwrap().stage_two.magic ^= 1).len(),
        1
    );
    assert_eq!(
        changed(&|p| p.staged.as_mut().unwrap().stage_two.abi_version += 1).len(),
        1
    );
    assert_eq!(
        changed(&|p| p.staged.as_mut().unwrap().stage_two.header_bytes += 4).len(),
        1
    );
    assert_eq!(
        changed(&|p| p.staged.as_mut().unwrap().stage_two.crc_offset += 4).len(),
        1
    );
    // Two words swapped in the facts' order: each lies where the code's
    // header holds the other.
    assert_eq!(
        changed(&|p| p.staged.as_mut().unwrap().stage_two.words.swap(2, 3)).len(),
        2
    );
}

/// What differs between a chip's core count, `LAYOUT.harts` and the
/// interrupt contract's harts (from which the runtime generates its vectors).
fn core_mismatches(profile: &Facts, layout: &Layout) -> Vec<String> {
    let mut found = Vec::new();
    let cores = u32::from(profile.properties.cores);
    if layout.harts != cores {
        found.push(format!(
            "cores: chip.toml {cores}, LAYOUT.harts {}",
            layout.harts
        ));
    }
    let harts = &profile.interrupts.as_ref().unwrap().harts;
    if *harts != (0..cores).collect::<Vec<_>>() {
        found.push(format!("[interrupts] harts {harts:?} for {cores} cores"));
    }
    found
}

#[test]
fn cores_and_harts_agree() {
    for (id, layout) in CHIPS {
        assert_eq!(
            core_mismatches(&profile(id), &layout),
            Vec::<String>::new(),
            "{id}"
        );
    }
}

#[test]
fn a_changed_core_fact_on_any_side_is_reported() {
    let (id, layout) = CHIPS[0];
    let base = profile(id);
    assert!(core_mismatches(&base, &layout).is_empty());

    let mut cores = base.clone();
    cores.properties.cores = 1;
    assert!(core_mismatches(&cores, &layout).len() >= 2);

    let mut harts = base.clone();
    harts.interrupts.as_mut().unwrap().harts.pop();
    assert_eq!(core_mismatches(&harts, &layout).len(), 1);

    let mut one_hart = layout;
    one_hart.harts = 1;
    assert_eq!(core_mismatches(&base, &one_hart).len(), 1);
}
