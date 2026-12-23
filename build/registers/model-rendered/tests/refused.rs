//! The programs no owner may build over the synthetic chip's variants:
//! each must fail to compile with its message. The cargo running this test
//! builds the portable libraries once, locked and offline, into a
//! directory of this process's own below `CARGO_TARGET_TMPDIR`, removed
//! when the cases end; rustc reads each program, with its variant's
//! rendering as its `pac` module, on its standard input and checks it
//! through code generation (`--emit=obj`), as an error of
//! post-monomorphization constant evaluation (E0080) is reported only
//! there. This is the repository's test exception for a program of the
//! pinned toolchain: nothing but the compilers' output is written.

use std::path::Path;

use oer_tools_test_ui_cases::Libraries;

/// The rendering of `variant`.
macro_rules! rendering {
    ($variant:literal) => {
        include_str!(concat!(env!("OUT_DIR"), "/", $variant, ".rs"))
    };
}

/// The compiler's errors on `main` over `rendered`, a program that must not
/// build, checked in the build directory of the case `name`.
fn refused(libraries: &Libraries, name: &str, rendered: &str, main: &str) -> String {
    libraries.refused(
        name,
        &format!("#![allow(dead_code, unused)]\nmod pac {{\n{rendered}\n}}\nuse pac::*;\n{main}"),
    )
}

/// Each case must fail to compile with its message: what an owner cannot
/// do. One program holds every case in its own function, so the compiler
/// reports each.
const FORBIDDEN: &[(&str, &str)] = &[
    // The handler only observes the configuration.
    (
        "fn observed(irq: &mut radio::Irq<oer_portable_machine_mmio::Host<'_>>) { irq.modify_config(|_| {}); }",
        "no method named `modify_config`",
    ),
    // The clear word of a snapshot is written only by its acknowledgement.
    (
        "fn clear(irq: &mut radio::Irq<oer_portable_machine_mmio::Host<'_>>) { irq.trigger_event_clr_rx(); }",
        "no method named `trigger_event_clr_rx`",
    ),
    // A write-only word has no read.
    (
        "fn command(task: &radio::Task<oer_portable_machine_mmio::Host<'_>>) { task.read_command(); }",
        "no method named `read_command`",
    ),
    // A readable word with a write-only lane has no generic writer.
    (
        "fn mixed(task: &mut radio::Task<oer_portable_machine_mmio::Host<'_>>) { task.modify_mixed(|_| {}); }",
        "no method named `modify_mixed`",
    ),
    // A word the hardware also writes is only read.
    (
        "fn hardware(task: &mut radio::Task<oer_portable_machine_mmio::Host<'_>>) { task.modify_hw(|_| {}); }",
        "no method named `modify_hw`",
    ),
    // An unknown field has no accessor.
    (
        "fn vague(task: &radio::Task<oer_portable_machine_mmio::Host<'_>>) { task.read_vague(); }",
        "no method named `read_vague`",
    ),
    // A word a read changes has none either.
    (
        "fn state(task: &radio::Task<oer_portable_machine_mmio::Host<'_>>) { task.read_state(); }",
        "no method named `read_state`",
    ),
    // An address field takes its typed address, never an integer.
    (
        "fn pointer(task: &mut radio::Task<oer_portable_machine_mmio::Host<'_>>) { task.modify_desc(|w| { w.set_ptr(0x4080_0000); }); }",
        "expected `DmaRef<RxDescriptor>`, found integer",
    ),
    // A field written only with its values takes no integer.
    (
        "fn values(task: &mut radio::Task<oer_portable_machine_mmio::Host<'_>>) { task.modify_config(|w| { w.set_mode(1); }); }",
        "expected `Mode`, found integer",
    ),
    // A bounded field takes its bounded type.
    (
        "fn bounded(task: &mut radio::Task<oer_portable_machine_mmio::Host<'_>>) { task.modify_config(|w| { w.set_level(3); }); }",
        "expected `LevelRange`, found integer",
    ),
    // An unclaimed word has no owner.
    (
        "fn unclaimed(task: &radio::Task<oer_portable_machine_mmio::Host<'_>>) { task.read_ch0_cnt(); }",
        "no method named `read_ch0_cnt`",
    ),
    // A part strobes only its own trigger fields.
    (
        "fn foreign(low: &mut etm::EtmLow<oer_portable_machine_mmio::Host<'_>>) { low.trigger_channel_enable_set_ch2(); }",
        "no method named `trigger_channel_enable_set_ch2`",
    ),
    // ... and holds only its own elements.
    (
        "fn element(high: &mut etm::EtmHigh<oer_portable_machine_mmio::Host<'_>>) { high.modify_ch0_event(|_| {}); }",
        "no method named `modify_ch0_event`",
    ),
    // A shared word is stored whole, never read and written back.
    (
        "fn shared(counter: &mut counter::Counter<oer_portable_machine_mmio::Host<'_>>) { counter.modify_latch(|_| {}); }",
        "no method named `modify_latch`",
    ),
    // A snapshot is made only by its sample.
    (
        "fn forged() -> radio::RadioEventsSnapshot { radio::RadioEventsSnapshot(3) }",
        "is private",
    ),
];

fn owners_refuse_what_their_parts_and_field_classes_forbid(libraries: &Libraries) {
    let program = FORBIDDEN
        .iter()
        .map(|(case, _)| *case)
        .collect::<Vec<_>>()
        .join("\n")
        + "\nfn main() {}\n";
    let stderr = refused(libraries, "forbidden", rendering!("fixture"), &program);
    for (case, message) in FORBIDDEN {
        assert!(stderr.contains(message), "{case}: {message}\n{stderr}");
    }
}

/// The high bits of a unit's address are one value for all of its instance's
/// memory: the build refuses a memory they do not cover.
fn a_memory_that_crosses_an_address_s_high_bits_is_refused(libraries: &Libraries) {
    let program = |end: &str| {
        format!(
            "struct Memory;\nimpl oer_portable_memory_dma::DmaWindow for Memory {{\n\
             const RANGE: core::ops::Range<u32> = 0x2f00_0000..{end};\n}}\n\
             fn main() {{\n\
             let mut words = [0_u32; 5];\n\
             let mut driver = Driver::new(oer_portable_machine_mmio::Block::host(&mut words).ok().unwrap());\n\
             driver.modify_window::<Memory>(|w| {{ w.set_node_high_prefix(); }});\n}}\n"
        )
    };
    let rendered = rendering!("unit_layouts");
    let stderr = refused(libraries, "crossing", rendered, &program("0x2f10_0001"));
    assert!(
        stderr.contains("the memory crosses the address's fixed high bits"),
        "{stderr}"
    );
}

fn observed_reads_and_exact_zero_publication_have_no_generic_writer(libraries: &Libraries) {
    for (variant, rendered) in [
        ("read_observed", rendering!("read_observed")),
        ("read_observed_mixed", rendering!("read_observed_mixed")),
    ] {
        for (index, forbidden) in [
            "task.modify_vague(|_| {});",
            "task.write_vague(|_| {});",
            "let _: Option<radio::vague::W> = None;",
        ]
        .into_iter()
        .enumerate()
        {
            let errors = refused(
                libraries,
                &format!("{variant}-{index}"),
                rendered,
                &format!(
                    "fn main() {{ let mut memory = [0; 128]; let (mut task, _) = radio::radio0_host(&mut memory).expect(\"host\"); {forbidden} }}"
                ),
            );
            assert!(
                errors.contains("E0599") || errors.contains("E0425"),
                "{errors}"
            );
        }
    }
}

fn a_part_of_several_sources_names_them_all_and_no_single_one(libraries: &Libraries) {
    let errors = refused(
        libraries,
        "two-sources",
        rendering!("two_sources"),
        "fn main() { let _ = <radio::Irq as oer_portable_machine_mmio::InterruptSource>::SOURCE; }",
    );
    assert!(
        errors.contains("InterruptSource` is not implemented"),
        "{errors}"
    );
}

fn the_reviewed_shapes_refuse_unadmitted_values(libraries: &Libraries) {
    let program = [
        // A data port's address takes its typed address.
        "fn port(task: &mut radio::Task<oer_portable_machine_mmio::Host<'_>>) { task.write_desc(0xdead_beef); }",
        // ARGUMENT is never written zero: the write takes it.
        "fn omitted(task: &mut radio::Task<oer_portable_machine_mmio::Host<'_>>) { task.write_command(|w: &mut radio::command::W| { w.set_opcode(radio::command::Opcode::Run); }); }",
        // The high field takes no integer.
        "fn high(task: &mut radio::Task<oer_portable_machine_mmio::Host<'_>>) { task.modify_high(|w| { w.set_address_high(0x1234); }); }",
        // The doorbell is rung only by its trigger.
        "fn ring(task: &mut radio::Task<oer_portable_machine_mmio::Host<'_>>) { task.modify_rxctl(|w| { w.set_append(true); }); }",
        // The step's write range wins over its complete enumeration.
        "fn step(mode: &mut counter::Mode<oer_portable_machine_mmio::Host<'_>>) { mode.modify_mode(|w| { w.set_step(counter::mode::Step::Off); }); }",
        // A zero-only trigger has no trigger.
        "fn quiet(task: &mut radio::Task<oer_portable_machine_mmio::Host<'_>>) { task.trigger_config_start(); }",
        "fn main() {}",
    ]
    .join("\n");
    let stderr = refused(libraries, "shapes", rendering!("shapes_refusing"), &program);
    for message in [
        "expected `DmaRef<RxDescriptor>`, found integer",
        "this method takes 2 arguments but 1 argument was supplied",
        "no method named `set_address_high` found",
        "no method named `set_append` found",
        "expected `StepRange`, found `Step`",
        "no method named `trigger_config_start` found",
    ] {
        assert!(stderr.contains(message), "{message}\n{stderr}");
    }
}

fn a_pointer_or_renders_on_its_part_and_reads_the_word_fresh(libraries: &Libraries) {
    // A pointer setter never takes an integer, its zero image aside.
    let refusal = refused(
        libraries,
        "pointer-or",
        rendering!("trigger_word_and_pointer_or"),
        "fn main() {\n    let mut memory = [0_u32; 0x40];\n    let (mut task, _irq) = radio::radio0_host(&mut memory).unwrap();\n    task.modify_low(|w| { w.set_address(0); });\n}\n",
    );
    assert!(refusal.contains("mismatched types"), "{refusal}");
}

fn layout_constant_values_are_checked_even_in_runtime_builders(libraries: &Libraries) {
    let errors = refused(
        libraries,
        "layout-constant",
        rendering!("layout_constant"),
        r#"fn main() {
            let _ = layouts::RxDescriptorControl::ZERO.with_owner_constant::<8>();
        }"#,
    );
    assert!(errors.contains("E0080"), "{errors}");
    assert!(errors.contains("the value fits the width"), "{errors}");
}

fn hart_geometry_accepts_one_and_three_and_rejects_runtime_constant_misuse(libraries: &Libraries) {
    for (n, rendered, mismatched) in [
        (1, rendering!("harts_1"), rendering!("harts_1_mismatched")),
        (3, rendering!("harts_3"), rendering!("harts_3_mismatched")),
    ] {
        let bad = refused(
            libraries,
            &format!("harts-{n}"),
            rendered,
            &format!("fn main() {{ let _ = Hart::constant::<{n}>(); }}"),
        );
        assert!(bad.contains("E0080"), "{bad}");
        let bad = refused(
            libraries,
            &format!("harts-{n}-mismatched"),
            mismatched,
            "fn main() {}",
        );
        assert!(bad.contains("mismatched types"), "{bad}");
    }
}

fn a_register_not_named_has_no_record_word(libraries: &Libraries) {
    let error = refused(
        libraries,
        "record-word-unnamed",
        rendering!("record_word"),
        r#"
fn main() {
    let mut memory = [0_u32; 0x40];
    let (task, _) = radio::radio0_host(&mut memory).unwrap();
    let _ = task.read_config().record_word();
}
"#,
    );
    assert!(error.contains("no method named `record_word`"), "{error}");
}

fn a_record_word_grants_no_status_writer(libraries: &Libraries) {
    let error = refused(
        libraries,
        "record-word-writer",
        rendering!("record_word"),
        r#"
fn main() {
    let mut memory = [0_u32; 0x40];
    let mut owner = radio::SecondEvents::host(&mut memory).expect("memory holds the block");
    owner.write_events(|_| {});
}
"#,
    );
    assert!(error.contains("no method named `write_events`"), "{error}");
}

fn a_shared_part_on_a_hart_local_instance_stores_its_images_with_its_hart_s_proof(
    libraries: &Libraries,
) {
    // Another hart's proof, a read, a generic store and the observer's
    // write do not build.
    for (index, (body, error)) in [
        (
            "let pending = radio::Pending::<1, _>::host(&mut memory).unwrap();\npending.pend(Index::constant::<1>(), &OnHart::<0>::host());",
            "expected `1`, found `0`",
        ),
        (
            "let pending = radio::Pending::<1, _>::host(&mut memory).unwrap();\nlet _ = pending.read_half(Index::constant::<1>());",
            "no method named `read_half`",
        ),
        (
            "let (mut task, _irq) = radio::radio0_host(&mut memory).unwrap();\ntask.write_half(Index::constant::<1>(), |w| { w.set_v(1); });",
            "no method named `write_half`",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let refusal = refused(
            libraries,
            &format!("pending-{index}"),
            rendering!("pending_bytes"),
            &format!(
                "fn main() {{\nuse oer_portable_values_bounded::Index;\nuse oer_portable_machine_riscv::OnHart;\nlet mut memory = [0_u32; 0x40];\n{body}\n}}"
            ),
        );
        assert!(refusal.contains(error), "{error}: {refusal}");
    }
}

/// A case: programs over the libraries that must not build.
type Case = fn(&Libraries);

/// Every case, by name.
const CASES: &[(&str, Case)] = &[
    (
        "a_memory_that_crosses_an_address_s_high_bits_is_refused",
        a_memory_that_crosses_an_address_s_high_bits_is_refused,
    ),
    (
        "owners_refuse_what_their_parts_and_field_classes_forbid",
        owners_refuse_what_their_parts_and_field_classes_forbid,
    ),
    (
        "observed_reads_and_exact_zero_publication_have_no_generic_writer",
        observed_reads_and_exact_zero_publication_have_no_generic_writer,
    ),
    (
        "a_part_of_several_sources_names_them_all_and_no_single_one",
        a_part_of_several_sources_names_them_all_and_no_single_one,
    ),
    (
        "the_reviewed_shapes_refuse_unadmitted_values",
        the_reviewed_shapes_refuse_unadmitted_values,
    ),
    (
        "a_pointer_or_renders_on_its_part_and_reads_the_word_fresh",
        a_pointer_or_renders_on_its_part_and_reads_the_word_fresh,
    ),
    (
        "layout_constant_values_are_checked_even_in_runtime_builders",
        layout_constant_values_are_checked_even_in_runtime_builders,
    ),
    (
        "hart_geometry_accepts_one_and_three_and_rejects_runtime_constant_misuse",
        hart_geometry_accepts_one_and_three_and_rejects_runtime_constant_misuse,
    ),
    (
        "a_register_not_named_has_no_record_word",
        a_register_not_named_has_no_record_word,
    ),
    (
        "a_record_word_grants_no_status_writer",
        a_record_word_grants_no_status_writer,
    ),
    (
        "a_shared_part_on_a_hart_local_instance_stores_its_images_with_its_hart_s_proof",
        a_shared_part_on_a_hart_local_instance_stores_its_images_with_its_hart_s_proof,
    ),
];

/// Each case runs on its own thread over the libraries, built once for
/// this process in its own directory below `CARGO_TARGET_TMPDIR`, which
/// their drop removes when the cases end, passed or not.
#[test]
fn the_programs_no_owner_may_build_are_refused() {
    let libraries = Libraries::build(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."),
        Path::new(env!("CARGO_TARGET_TMPDIR")),
        "model-rendered-refused",
        &[
            ("oer-portable-machine-mmio", &[]),
            ("oer-portable-values-bounded", &[]),
            ("oer-portable-memory-dma", &[]),
            ("oer-portable-machine-riscv", &["test-support"]),
            ("bytemuck", &["derive", "min_const_generics"]),
        ],
    );
    let libraries = &libraries;
    let failed: Vec<&str> = std::thread::scope(|scope| {
        let running: Vec<_> = CASES
            .iter()
            .map(|(name, case)| (*name, scope.spawn(move || case(libraries))))
            .collect();
        running
            .into_iter()
            .filter_map(|(name, running)| running.join().is_err().then_some(name))
            .collect()
    });
    assert!(failed.is_empty(), "the cases that failed: {failed:?}");
}
