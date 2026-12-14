use super::*;
use crate::stack::tests::{Code, LOAD_RA, RET, SAVE_RA, SP_DOWN_16, SP_UP_16, TEXT, call, image};
use oer_tools_analysis_riscv_decode::Offset;
use oer_tools_image_stack::{Class, HartStack, LevelStack, TableEntry};

const BOOT: u32 = 3;
const OTHER: u32 = 7;
const SECONDARY: u32 = TEXT + 24;
const DEEPEST: u32 = TEXT + 48;
const SHORT: u32 = TEXT + 72;
const SECTION: u32 = TEXT + 96;

fn graph(secondary: u32, section: &'static str) -> Image {
    let function = |name, frame, transfer| Code {
        name,
        frame: Some(frame),
        words: vec![SP_DOWN_16, SAVE_RA, transfer, LOAD_RA, SP_UP_16, RET],
    };
    image(
        &[
            function("boot", 16, call(TEXT + 8, SECTION)),
            function("secondary", 16, secondary),
            function("deepest", 64, 0x13),
            function("short_handler", 16, call(SHORT + 8, SECTION)),
            Code {
                name: section,
                frame: Some(0),
                words: vec![RET],
            },
        ],
        &[],
    )
}

fn entries() -> BTreeMap<(u32, Address<oer_tools_analysis_riscv_decode::Image>), String> {
    BTreeMap::from([
        ((BOOT, Address::new(TEXT)), "boot entry".into()),
        ((OTHER, Address::new(SECONDARY)), "secondary entry".into()),
    ])
}

#[test]
fn a_foreign_entry_cannot_acquire_or_release_the_section() {
    for section in [ENTRIES[0], ENTRIES[1]] {
        let image = graph(call(SECONDARY + 8, SECTION), section);
        let error = audit_roots(&image, &entries(), BOOT)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("secondary entry on hart 7 reaches"),
            "{error}"
        );
        assert!(error.contains(section), "{error}");
    }
}

#[test]
fn only_the_declared_hart_may_use_the_section() {
    let image = graph(0x13, ENTRIES[0]);
    let report = audit_roots(&image, &entries(), BOOT).unwrap().render();
    assert!(
        report.contains("secondary entry\tproven unreachable"),
        "{report}"
    );
    assert!(audit_roots(&image, &entries(), OTHER).is_err());
}

#[test]
fn the_report_names_each_caller_of_the_section_by_name_and_address() {
    let image = graph(0x13, ENTRIES[0]);
    let report = audit_roots(&image, &entries(), BOOT).unwrap().render();
    let tail = report
        .split("caller\taddress\n")
        .nth(1)
        .expect("the callers' rows");
    assert_eq!(
        tail,
        format!("{}\t{SECTION:#010x}\n", ENTRIES[0]),
        "{report}"
    );
}

#[test]
fn a_report_without_a_caller_says_none() {
    let image = graph(0x13, "unrelated");
    let report = audit_roots(&image, &entries(), BOOT).unwrap().render();
    assert!(report.ends_with("caller\taddress\nnone\n"), "{report}");
}

#[test]
fn a_foreign_hole_is_refused_even_without_a_linked_section() {
    let image = graph(0x0007_80e7, "unrelated"); // jalr ra, 0(a5)
    let error = audit_roots(&image, &entries(), BOOT)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("cannot prove secondary entry on hart 7"),
        "{error}"
    );
    assert!(error.contains("unresolved"), "{error}");
    // Current one-hart images keep their partial task bounds on the declared hart.
    let local = BTreeMap::from([(
        (BOOT, Address::new(SECONDARY)),
        "local partial entry".into(),
    )]);
    audit_roots(&image, &local, BOOT).unwrap();
}

fn policy() -> StackPolicy {
    toml::from_str(&format!(
        r#"
schema = 6
max_move_bytes = 4096
analysis_task_stack_bytes = 1024
coverage_policy = "coverage.toml"
[core.{BOOT}.task_stack]
root = "boot"
storage_symbol = "boot_stack"
[core.{BOOT}.interrupt_stack]
[core.{OTHER}.task_stack]
root = "secondary"
storage_symbol = "secondary_stack"
[core.{OTHER}.interrupt_stack]
"#
    ))
    .unwrap()
}

#[test]
fn every_handler_and_exception_is_a_root_including_the_shorter_handler() {
    let image = graph(0x13, ENTRIES[0]);
    let bound = image
        .analysis
        .bound_with(Address::new(DEEPEST), &image.resolutions)
        .unwrap();
    let level = LevelStack {
        level: 1,
        bytes: bound.bytes,
        partial: bound.partial,
        frame: Offset::new(0),
        bound,
    };
    let harts = vec![HartStack {
        core: OTHER,
        levels: vec![level.clone()],
        exception: level,
        exception_copies: 1,
        bytes: Some(Offset::new(128)),
        partial: Offset::new(128),
    }];
    let table = [DEEPEST, SHORT].map(|handler| TableEntry {
        kind: oer_tools_image_stack::Kind::Routed {
            source: handler,
            class: Class::Hardware,
        },
        line: handler,
        level: 1,
        core: OTHER,
        handler: Some(Address::new(handler)),
    });
    let roots = roots(&image, &policy(), &table, &harts).unwrap();
    assert!(roots.contains_key(&(OTHER, Address::new(SHORT))));
    assert!(roots[&(OTHER, Address::new(DEEPEST))].contains("exception"));
    let error = audit_roots(&image, &roots, BOOT).unwrap_err().to_string();
    assert!(error.contains("hart7-P1-handler"), "{error}");
    assert!(error.contains(ENTRIES[0]), "{error}");
}

#[test]
fn a_task_poll_or_start_payload_reached_from_another_hart_is_refused() {
    // A resolved indirect entry into task/payload code uses the existing walk.
    let mut image = graph(0x0007_80e7, ENTRIES[0]);
    image.resolutions.add(
        Address::new(SECONDARY + 8),
        oer_tools_image_stack::Fact::FieldType,
        [Address::new(SHORT)],
    );
    assert!(audit_roots(&image, &entries(), BOOT).is_err());
}

#[test]
fn an_inlined_section_shim_is_detected_in_its_containing_function() {
    // The runtime's `entry` with the critical-section shim inlined into it
    // (`fixtures/README.md`).
    let image = crate::stack::tests::from_bytes(
        include_bytes!("../../fixtures/inlined-section/fixture.elf").to_vec(),
    );
    assert!(image.symbol(ENTRIES[0]).is_none());
    let owners = callers(&image);
    assert!(!owners.is_empty());
    let root = image.address_of("oer_chips_family_platform_runtime::entry")[0];
    assert!(owners.contains(&root));
    let roots = BTreeMap::from([((OTHER, root), "foreign inlined section".into())]);
    let error = audit_roots(&image, &roots, BOOT).unwrap_err().to_string();
    assert!(error.contains("reaches"), "{error}");
}
