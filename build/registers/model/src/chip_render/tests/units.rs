//! A unit's instances in a chip: their PAC, and what the root and the
//! policy may say of them.

use super::try_render;

const DIRECTORY: &str = "ip/vendor/pulse";

const TYPE: &str = r#"
[type]
name = "PULSE"
description = "A synthetic pulse counter."
sources = ["PULSE_MANUAL"]

[[interrupt-outputs]]
name = "FIRST"
sources = ["PULSE_MANUAL"]

[[interrupt-outputs]]
name = "SECOND"
sources = ["PULSE_MANUAL"]

[review]
sources = ["PULSE_MANUAL"]
provenance = "imported"
accuracy = "exact"
completeness = "complete"
naming = "vendor"

[[registers]]
name = "CONTROL"
offset = 0x0

[[registers.fields]]
name = "GO"
bits = "0"
class = "plain"

[[registers]]
name = "STATUS"
offset = 0x4

[[registers.fields]]
name = "ENDED"
bits = "0"
class = "read-only"

[[registers]]
name = "CLEAR"
offset = 0x8

[[registers.fields]]
name = "FIRST_CLR"
bits = "0"
class = "write-trigger"

[[registers.fields]]
name = "SECOND_CLR"
bits = "1"
class = "write-trigger"
"#;

const UNIT: &str = r#"
[inputs]
clocks = ["count"]
sources = ["PULSE_MANUAL"]

[[divisions]]
name = "Counter"
description = "The count."
registers = ["CONTROL"]
sources = ["PULSE_MANUAL"]

[[divisions]]
name = "FirstInterrupt"
description = "The status and the first strobe."
registers = ["STATUS"]
triggers = [{ register = "CLEAR", fields = ["FIRST_CLR"] }]
interrupt = "FIRST"
sources = ["PULSE_MANUAL"]

[[divisions]]
name = "SecondInterrupt"
description = "The second strobe."
triggers = [{ register = "CLEAR", fields = ["SECOND_CLR"] }]
interrupt = "SECOND"
sources = ["PULSE_MANUAL"]
"#;

const SOURCES: &str = "[[sources]]\nid = \"PULSE_MANUAL\"\ndescription = \"Its manual.\"\n";

/// The unit's one structure in RAM.
const LAYOUT: &str = r#"
[layout]
name = "PULSE_RECORD"
description = "What the counter leaves of a pulse."
size = 4
align = 4

[layout.review]
sources = ["PULSE_MANUAL"]
provenance = "reviewed"
accuracy = "exact"
completeness = "complete"
naming = "descriptive"

[[layout.words]]
name = "CONTROL"
offset = 0x0
access = "shared"

[[layout.words.fields]]
name = "ENDED"
bits = "0"
writer = "hardware"
description = "The pulse has ended."
"#;

/// Two instances of the unit, every output and clock of each bound.
const INSTANCES: &str = r#"
[[instances]]
name = "PULSE0"
type = "PULSE"
base = 0x60008000
extent = { size = 0x100 }
sources = ["SRC_HEADER"]
clocks = [{ role = "count", field = "RADIO0.RAD_ENABLE.RX", sources = ["SRC_HEADER"] }]

[[instances]]
name = "PULSE1"
type = "PULSE"
base = 0x60009000
extent = { size = 0x100 }
sources = ["SRC_HEADER"]
clocks = [{ role = "count", field = "RADIO1.RAD_CONFIG.RAD_ENABLE", sources = ["SRC_HEADER"] }]

[[interrupts]]
name = "PULSE0_FIRST"
source = 3
instance = "PULSE0"
output = "FIRST"
sources = ["SRC_HEADER"]

[[interrupts]]
name = "PULSE0_SECOND"
source = 4
instance = "PULSE0"
output = "SECOND"
sources = ["SRC_HEADER"]

[[interrupts]]
name = "PULSE1_FIRST"
source = 5
instance = "PULSE1"
output = "FIRST"
sources = ["SRC_HEADER"]

[[interrupts]]
name = "PULSE1_SECOND"
source = 6
instance = "PULSE1"
output = "SECOND"
sources = ["SRC_HEADER"]

[[unbound-interrupts]]"#;

/// The first instance's every division has an owner; of the second only the
/// first handler's.
const PARTITIONS: &str = r#"
[[partitions]]
name = "PulsePeripherals"
member = "pulses"
description = "The pulse counters."

[[partitions.parts]]
name = "Counter0"
instance = "PULSE0"
division = "Counter"

[[partitions.parts]]
name = "First0"
instance = "PULSE0"
division = "FirstInterrupt"

[[partitions.parts]]
name = "Second0"
instance = "PULSE0"
division = "SecondInterrupt"

[[partitions.parts]]
name = "First1"
instance = "PULSE1"
division = "FirstInterrupt"

[[partitions]]"#;

/// The synthetic chip with the unit, `edits` applied to its texts: `(from,
/// to)` once each, in whichever of them holds `from`: its rendering or the
/// refusal.
fn with_unit(edits: &[(&str, &str)]) -> Result<String, String> {
    rendered_with(&texts(edits))
}

/// The unit's two files, its instances, its parts and its layout, `edits`
/// applied.
fn texts(edits: &[(&str, &str)]) -> [String; 5] {
    let mut texts = [TYPE, UNIT, INSTANCES, PARTITIONS, LAYOUT].map(str::to_owned);
    for (from, to) in edits {
        let text = texts
            .iter_mut()
            .find(|text| text.contains(from))
            .unwrap_or_else(|| panic!("no text holds {from:?}"));
        *text = text.replacen(from, to, 1);
    }
    texts
}

fn rendered_with(texts: &[String; 5]) -> Result<String, String> {
    rendered_beside(texts, &[])
}

/// The same with `beside` applied to the chip's own files.
fn rendered_beside(
    [block, unit, instances, partitions, layout]: &[String; 5],
    beside: &[(&str, &str, &str)],
) -> Result<String, String> {
    let facts = |file: &str| format!("{DIRECTORY}/facts/{file}");
    let type_path = facts("type.toml");
    let unit_path = facts("unit.toml");
    let sources_path = facts("sources.toml");
    let layout_path = facts("layouts/record.toml");
    // The gates of its clocks carry named values.
    let gate = |name: &str| format!("name = \"{name}\"\nbits = \"0\"\nclass = \"plain\"\n");
    let named = |name: &str| {
        format!(
            "{}values = [{{ name = \"GATED\", value = 0 }}, {{ name = \"RUNNING\", value = 1 }}]\n",
            gate(name)
        )
    };
    let (rx, enable) = (gate("RX"), gate("RAD_ENABLE"));
    let (named_rx, named_enable) = (named("RX"), named("RAD_ENABLE"));
    let units = format!("units = [\"{DIRECTORY}\"]\nlayouts = [");
    let mut edits = vec![
        ("types/radio.toml", rx.as_str(), named_rx.as_str()),
        ("types/radio.toml", &enable, &named_enable),
        ("chip.toml", "count = 3", "count = 7"),
        ("chip.toml", "layouts = [", &units),
        ("chip.toml", "[[unbound-interrupts]]", instances),
        ("policy.toml", "[[partitions]]", partitions),
        (&type_path, "", block),
        (&unit_path, "", unit),
        (&sources_path, "", SOURCES),
        (&layout_path, "", layout),
    ];
    edits.extend_from_slice(beside);
    try_render(&edits)
}

fn refusal(edits: &[(&str, &str)]) -> String {
    match with_unit(edits) {
        Ok(_) => panic!("the chip renders with {edits:?}"),
        Err(error) => error,
    }
}

/// A field carries a layout of what states its type: a unit's of the unit's,
/// a chip's of the chip's.
#[test]
fn a_unit_s_layout_is_the_unit_s_alone() {
    let go = "name = \"GO\"\nbits = \"0\"\nclass = \"plain\"";
    let carrying = |range: &str| format!("{go}\ncarries = [\"{range}\"]");
    let rust = with_unit(&[(go, &carrying("PULSE_RECORD.CONTROL"))])
        .expect("the unit's field carries the unit's layout");
    assert!(
        !rust.contains("pub struct PulseRecord"),
        "the layout is the unit's crate's"
    );
    let error = refusal(&[(go, &carrying("RX_DESCRIPTOR.CONTROL"))]);
    assert!(
        error.contains("RX_DESCRIPTOR.CONTROL names no layout range"),
        "{error}"
    );
}

/// What a unit places for an address is a type over its instance's memory: the
/// chip names its own window for the instance and for each such type.
#[test]
fn a_unit_s_node_lies_in_the_chip_s_window() {
    let rust = with_unit(&[
        (
            "align = 4\n\n[layout.review]",
            "align = 4\nplacement = [\"dma-window\"]\n\n[layout.review]",
        ),
        (
            "name = \"GO\"\nbits = \"0\"\nclass = \"plain\"",
            "name = \"NODE\"\nbits = \"31:0\"\nclass = \"plain\"\npointer = { points-to = \"PULSE_RECORD\", placement = \"dma-window\", encoding = { width = 32, shift = 0 }, sources = [\"PULSE_MANUAL\"] }",
        ),
    ])
    .expect("the chip with a unit that holds addresses renders");
    let module = "oer_ip_vendor_pulse_block::registers::layouts";
    for line in [
        "impl oer_portable_machine_mmio::Addresses for Pulse1 {".to_owned(),
        format!("pub use {module}::*;"),
        format!("pub type PulseRecord = {module}::PulseRecord<DmaWindow>;"),
    ] {
        assert!(rust.contains(&line), "no {line:?}");
    }
    // A word without an address is the glob's.
    assert!(!rust.contains("pub type PulseRecordControl"));
}

#[test]
fn a_unit_s_type_is_its_crate_s_and_its_instances_are_the_chip_s() {
    let rust = with_unit(&[]).expect("the chip with a unit renders");
    let module = "oer_ip_vendor_pulse_block::registers";
    for line in [
        format!("impl {module}::Outputs for Pulse0 {{"),
        "const FIRST: oer_portable_machine_mmio::SourceNumber = super::Interrupt::PULSE0_FIRST.source();"
            .to_owned(),
        "const SECOND: oer_portable_machine_mmio::SourceNumber = super::Interrupt::PULSE1_SECOND.source();"
            .to_owned(),
        format!(
            "pub counter0: {module}::Counter<P::At<super::instances::Pulse0>>,"
        ),
        format!(
            "pub first1: {module}::FirstInterrupt<P::At<super::instances::Pulse1>>,"
        ),
        // Each claim's block and what the unit divides it into; the second
        // instance's other handler is given to nobody, and its counter,
        // which no part names, is not claimed at all.
        format!(
            "oer_portable_machine_mmio::Block<oer_portable_machine_mmio::At<super::instances::Pulse1>, {module}::PulseDivision>"
        ),
        format!(",) = {module}::pulse_divide(unit_1);"),
        format!(", _,) = {module}::pulse_divide(unit_2);"),
    ] {
        assert!(rust.contains(&line), "no {line:?}");
    }
    assert!(
        !rust.contains("pub mod pulse {"),
        "the module is the unit's"
    );
    assert_eq!(rust.matches(&format!("{module}::CounterWords>")).count(), 1);
    assert!(!rust.contains("unit_3"), "three claims");
}

/// The first instance's clock, behind whose gate its registers stand from `from` on.
fn behind_a_gate(from: u32) -> (&'static str, String) {
    let row = "field = \"RADIO0.RAD_ENABLE.RX\", sources = [\"SRC_HEADER\"]";
    (
        row,
        format!("{row}, registers = {{ from = {from}, sources = [\"SRC_HEADER\"] }}"),
    )
}

#[test]
fn a_division_behind_a_gate_is_given_out_shut_and_its_handler_s_is_not() {
    let (row, gated) = behind_a_gate(0);
    let rust = with_unit(&[(row, &gated)]).expect("the chip renders");
    let module = "oer_ip_vendor_pulse_block::registers";
    let place = |instance| format!("P::At<super::instances::{instance}>");
    let counter = format!("{module}::Counter<{}>", place("Pulse0"));
    assert!(
        rust.contains(&format!(
            "pub counter0: oer_portable_machine_mmio::Shut<{counter}, {module}::clocks::Count>,"
        )),
        "{rust}"
    );
    // By the root's one partition, and by the same over a test's hook.
    assert_eq!(
        rust.matches("oer_portable_machine_mmio::Shut::new(")
            .count(),
        2
    );
    assert!(rust.contains(&format!(
        "counter0: oer_portable_machine_mmio::Shut::new({module}::Counter::new("
    )));
    // The gate's owner knows the instance and no unit.
    assert!(rust.contains(&format!("pub type Pulse0 = {module}::clocks::Count;")));
    assert!(rust.contains(&format!(
        "pub first0: {module}::FirstInterrupt<{}>,",
        place("Pulse0")
    )));
}

/// The unit with the power of its memories, `edits` applied: the first instance's registers stand on theirs, and the
/// second says nothing of its own.
fn with_power(edits: &[(&str, &str)]) -> Result<String, String> {
    let row = |field: &str, registers: &str| {
        format!(
            "powers = [{{ role = \"memories\", field = \"COUNTER.MODE.{field}\", \
             sources = [\"SRC_HEADER\"]{registers} }}]\n"
        )
    };
    let behind = ", registers = { sources = [\"SRC_HEADER\"] }";
    let first = "clocks = [{ role = \"count\", field = \"RADIO0";
    let second = "clocks = [{ role = \"count\", field = \"RADIO1";
    let mut all = vec![
        (
            "clocks = [\"count\"]\n".to_owned(),
            "clocks = [\"count\"]\npowers = [\"memories\"]\n".to_owned(),
        ),
        (first.to_owned(), row("PULSE0_OFF", behind) + first),
        (second.to_owned(), row("PULSE1_OFF", "") + second),
    ];
    all.extend(
        edits
            .iter()
            .map(|(from, to)| ((*from).to_owned(), (*to).to_owned())),
    );
    let all: Vec<_> = all
        .iter()
        .map(|(from, to)| (from.as_str(), to.as_str()))
        .collect();
    let step = "name = \"STEP\"\nbits = \"3:0\"\nclass = \"plain\"\n";
    let switch = |name: &str, bit: u8| {
        format!(
            "\n[[registers.fields]]\nname = \"{name}\"\nbits = \"{bit}\"\nclass = \"plain\"\n\
             values = [{{ name = \"ON\", value = 0 }}, {{ name = \"OFF\", value = 1 }}]\n"
        )
    };
    rendered_beside(
        &texts(&all),
        &[(
            "types/counter.toml",
            step,
            &(step.to_owned() + &switch("PULSE0_OFF", 4) + &switch("PULSE1_OFF", 5)),
        )],
    )
}

/// A division on two things names both, the clock first, and the gate's owner is told of the clock alone.
#[test]
fn a_division_on_a_clock_and_a_power_is_shut_by_both() {
    let (row, gated) = behind_a_gate(0);
    let rust = with_power(&[(row, &gated)]).expect("the chip renders");
    let module = "oer_ip_vendor_pulse_block::registers";
    assert!(
        rust.contains(&format!(
            ", ({module}::clocks::Count, {module}::powers::Memories)>,"
        )),
        "{rust}"
    );
    assert!(rust.contains(&format!("pub type Pulse0 = {module}::clocks::Count;")));
    // One without the clock's row stands on the power alone, and no gate's owner is told of it.
    let rust = with_power(&[]).expect("the chip renders");
    assert!(rust.contains(&format!(", {module}::powers::Memories>,")));
    assert!(!rust.contains("pub mod gates"));
}

/// What a board showed the registers to stand on shuts them as a gate does, beside the gate, and no gate's owner is told
/// of it. A division with no word before `before` is not of it.
#[test]
fn a_division_on_a_condition_is_shut_by_it_before_its_end_alone() {
    let (field, gated) = behind_a_gate(0);
    let first = "clocks = [{ role = \"count\", field = \"RADIO0";
    let second = "clocks = [{ role = \"count\", field = \"RADIO1";
    let with = |rest: &str, edits: &[(&str, &str)]| {
        let bound = |clocks: &str| {
            format!(
                "conditions = [{{ role = \"state\", {rest}sources = [\"SRC_HEADER\"] }}]\n{clocks}"
            )
        };
        let (one, other) = (bound(first), bound(second));
        let asked = "clocks = [\"count\"]\nconditions = [\"state\"]\n";
        let mut all = vec![
            ("clocks = [\"count\"]\n", asked),
            (first, one.as_str()),
            (second, other.as_str()),
        ];
        all.extend_from_slice(edits);
        with_unit(&all).expect("the chip renders")
    };
    let module = "oer_ip_vendor_pulse_block::registers";
    let alone = format!(", {module}::conditions::State>,");
    let rust = with("", &[]);
    assert!(rust.contains(&alone), "{rust}");
    assert!(!rust.contains("pub mod gates"));
    let rust = with("", &[(field, &gated)]);
    assert!(rust.contains(&format!(
        ", ({module}::clocks::Count, {module}::conditions::State)>,"
    )));
    assert!(rust.contains(&format!("pub type Pulse0 = {module}::clocks::Count;")));

    let word = "name = \"CONTROL\"\noffset = 0x0\n";
    let later = "name = \"CONTROL\"\noffset = 0x20\n";
    assert!(with("before = 0x24, ", &[(word, later)]).contains(&alone));
    assert!(!with("before = 0x20, ", &[(word, later)]).contains("Shut<"));
}

/// The words of a division lie before the gate's: nothing of it is behind.
#[test]
fn a_division_before_the_registers_of_a_gate_is_given_out_open() {
    let (row, gated) = behind_a_gate(0xfc);
    let rust = with_unit(&[(row, &gated)]).expect("the chip renders");
    assert!(!rust.contains("Shut"));
}

/// The unit with a reset, whose two instances' lines lie in one word; `values` are the
/// second line's, and `flags` the part's that holds the word.
fn with_resets(values: &str, flags: &str) -> Result<String, String> {
    let row = |field: &str| {
        format!(
            "resets = [{{ role = \"block\", field = \"COUNTER.MODE.{field}\", sources = [\"SRC_HEADER\"] }}]\n"
        )
    };
    let first = "clocks = [{ role = \"count\", field = \"RADIO0";
    let second = "clocks = [{ role = \"count\", field = \"RADIO1";
    let texts = texts(&[
        (
            "clocks = [\"count\"]\n",
            "clocks = [\"count\"]\nresets = [\"block\"]\n",
        ),
        (first, &(row("PULSE0_RST") + first)),
        (second, &(row("PULSE1_RST") + second)),
    ]);
    let step = "name = \"STEP\"\nbits = \"3:0\"\nclass = \"plain\"\n";
    let line = |name: &str, bit: u8, values: &str| {
        format!(
            "\n[[registers.fields]]\nname = \"{name}\"\nbits = \"{bit}\"\nclass = \"plain\"\n{values}"
        )
    };
    let mode = "name = \"Mode\"\ninstance = \"COUNTER\"\nregisters = [\"MODE\"]\n";
    rendered_beside(
        &texts,
        &[
            (
                "types/counter.toml",
                step,
                &(step.to_owned() + &line("PULSE0_RST", 4, RESET) + &line("PULSE1_RST", 5, values)),
            ),
            ("policy.toml", mode, &(mode.to_owned() + flags)),
        ],
    )
}

const RESET: &str =
    "values = [{ name = \"RELEASED\", value = 0 }, { name = \"ASSERTED\", value = 1 }]\n";
const LENT: &str = "lent = true\ndescription = \"Lent.\"\nsources = [\"SRC_DRIVER\"]\n";

#[test]
fn a_lent_line_is_the_reset_of_its_own_instance_alone() {
    let rust = with_resets(RESET, LENT).expect("the chip with the lent lines renders");
    let role = "oer_ip_vendor_pulse_block::registers::resets::Block";
    for (instance, view) in [("Pulse0", "ModePulse0"), ("Pulse1", "ModePulse1")] {
        let bound = rust
            .split_once(&format!(
                "impl oer_portable_machine_mmio::Resets<{role}> for super::instances::{instance} {{"
            ))
            .unwrap_or_else(|| panic!("{instance} has no line in\n{rust}"))
            .1
            .split_once('}')
            .expect("the end")
            .0;
        assert!(
            bound.contains(&format!("type Line<'a> = {view}<'a,")),
            "{bound}"
        );
        let line = rust
            .split_once(&format!(
                "oer_portable_machine_mmio::ResetLine<{role}> for {view}<'_, P> {{"
            ))
            .unwrap_or_else(|| panic!("{view} is no line in\n{rust}"))
            .1;
        let (assert, release) = line.split_once("fn release").expect("both operations");
        assert!(assert.contains("::Asserted)") && !assert.contains("::Released)"));
        assert!(
            release
                .split_once('}')
                .expect("the end")
                .0
                .contains("::Released)")
        );
    }
}

#[test]
fn a_reset_in_a_word_that_nobody_lends_is_no_line_of_its_instance() {
    let rust = with_resets(RESET, "").expect("the chip with the owner's resets renders");
    assert!(
        rust.contains("fn set_pulse0_block_reset(&mut self"),
        "{rust}"
    );
    assert!(!rust.contains("Resets<") && !rust.contains("ResetLine<"));
}

#[test]
fn the_line_of_a_unit_s_reset_says_which_value_holds_it() {
    let error = with_resets(
        "values = [{ name = \"CLOSED\", value = 0 }, { name = \"OPEN\", value = 1 }]\n",
        LENT,
    )
    .expect_err("a line without the two names is refused");
    assert!(error.contains("ASSERTED and RELEASED"), "{error}");
}

#[test]
fn an_instance_binds_every_role_and_every_output_its_unit_asks_for() {
    for (edit, reason) in [
        (
            (
                "clocks = [{ role = \"count\", field = \"RADIO1.RAD_CONFIG.RAD_ENABLE\", sources = [\"SRC_HEADER\"] }]\n",
                "",
            ),
            "leaves the clock count of PULSE unbound",
        ),
        (
            (
                "role = \"count\", field = \"RADIO1",
                "role = \"bus\", field = \"RADIO1",
            ),
            "binds the clock bus, which PULSE does not ask for",
        ),
        (
            (
                "clocks = [{ role = \"count\", field = \"RADIO1",
                "resets = [{ role = \"count\", field = \"RADIO1",
            ),
            "leaves the clock count of PULSE unbound",
        ),
        (
            (
                "source = 6\ninstance = \"PULSE1\"\noutput = \"SECOND\"",
                "source = 6\ninstance = \"COUNTER\"",
            ),
            "binds 0 interrupt sources to the output SECOND",
        ),
        (
            (
                "source = 6\ninstance = \"PULSE1\"\noutput = \"SECOND\"",
                "source = 6\ninstance = \"PULSE1\"\noutput = \"FIRST\"",
            ),
            "binds 2 interrupt sources to the output FIRST",
        ),
        (
            (
                "name = \"PULSE1\"\ntype = \"PULSE\"\n",
                "name = \"PULSE1\"\ntype = \"PULSE\"\nmuxes = [{ role = \"bus\", field = \"RADIO1.RAD_CONFIG.RAD_ENABLE\", inputs = { 0 = \"XTAL\" }, sources = [\"SRC_HEADER\"] }]\n",
            ),
            "binds the mux bus before no clock",
        ),
        (
            ("RADIO1.RAD_CONFIG.RAD_ENABLE", "PULSE0.CONTROL.GO"),
            "a unit's field gates",
        ),
    ] {
        let error = refusal(&[edit]);
        assert!(error.contains(reason), "{error}");
    }
}

/// The row by which the chip gates the clock of `PULSE1`.
const GATED: &str = "clocks = [{ role = \"count\", field = \"RADIO1.RAD_CONFIG.RAD_ENABLE\", sources = [\"SRC_HEADER\"] }]\n";

#[test]
fn a_clock_that_no_bit_shuts_is_said_so_and_binds_its_role() {
    let ungated =
        |role: &str| format!("ungated = [{{ role = \"{role}\", sources = [\"SRC_HEADER\"] }}]\n");
    rendered_with(&texts(&[(GATED, &ungated("count"))]))
        .expect("the clock is bound without a gate");
    let error = refusal(&[(GATED, &ungated("bus"))]);
    assert!(
        error.contains("binds the clock bus, which PULSE does not ask for"),
        "{error}"
    );
    let error = refusal(&[(GATED, &format!("{GATED}{}", ungated("count")))]);
    assert!(error.contains("a clock has a gate or has none"), "{error}");
}

/// The chip whose instance of `PULSE` has a mux of each of `roles`.
fn with_muxes(roles: &[&str]) -> Result<String, String> {
    let rows: String = roles
        .iter()
        .map(|role| format!("{{ role = \"{role}\", field = \"RADIO1.RAD_ENABLE.TX\", inputs = {{ 0 = \"XTAL\" }}, sources = [\"SRC_HEADER\"] }}, "))
        .collect();
    // The chip's own table of clock sources stands before the instances.
    let to = format!("name = \"PULSE1\"\ntype = \"PULSE\"\nmuxes = [{rows}]\n");
    let mut chip = texts(&[("name = \"PULSE1\"\ntype = \"PULSE\"\n", to.as_str())]);
    let [_, _, instances, ..] = &mut chip;
    instances.insert_str(
        0,
        "[[clock-sources]]\nname = \"XTAL\"\nsources = [\"SRC_HEADER\"]\n\n",
    );
    rendered_with(&chip)
}

#[test]
fn a_mux_is_named_by_the_clock_it_stands_before_and_by_its_source_where_there_are_several() {
    for roles in [&["count"][..], &["count-osc-slow", "count-32k"]] {
        if let Err(error) = with_muxes(roles) {
            panic!("{roles:?}: {error}");
        }
    }
    // Another clock, one whose name only begins alike, and no source behind the hyphen.
    for role in ["bus-osc-slow", "counter", "count-"] {
        let Err(error) = with_muxes(&[role]) else {
            panic!("{role} stands before no clock of the unit");
        };
        assert!(
            error.contains(&format!("binds the mux {role} before no clock")),
            "{error}"
        );
    }
}

#[test]
fn a_part_of_a_unit_s_instance_names_its_division_and_nothing_else() {
    let last = "instance = \"PULSE1\"\ndivision = \"FirstInterrupt\"\n";
    for (to, reason) in [
        (
            "instance = \"PULSE1\"\nregisters = [\"STATUS\"]\n",
            "names no division of PULSE",
        ),
        (
            "instance = \"PULSE1\"\ndivision = \"ThirdInterrupt\"\n",
            "ThirdInterrupt is no division of PULSE",
        ),
        (
            "instance = \"PULSE1\"\ndivision = \"FirstInterrupt\"\nregisters = [\"STATUS\"]\n",
            "states more than its division",
        ),
        (
            "instance = \"PULSE1\"\ndivision = \"FirstInterrupt\"\ninterrupt = \"PULSE1_SECOND\"\n",
            "states more than its division",
        ),
        (
            "instance = \"RADIO0\"\ndivision = \"FirstInterrupt\"\n",
            "RADIO0 is no instance of a unit",
        ),
        (
            "instance = \"PULSE0\"\ndivision = \"FirstInterrupt\"\n",
            "is held by part PulsePeripherals.First0 already",
        ),
    ] {
        let error = refusal(&[(last, to)]);
        assert!(error.contains(reason), "{error}");
    }
}

#[test]
fn no_row_of_the_policy_describes_a_unit_s_word() {
    for (row, named) in [
        (
            "[[unclaimed]]\ninstance = \"PULSE1\"\nregisters = [\"CONTROL\"]\nreason = \"No owner.\"\n",
            "unclaimed",
        ),
        (
            "[[unclaimed]]\ninstances = [\"PULSE1\"]\nreason = \"No owner.\"\n",
            "already",
        ),
        (
            "[[record-words]]\nregister = \"PULSE0.STATUS\"\nreason = \"A record.\"\nsources = [\"SRC_DRIVER\"]\n",
            "PULSE0.STATUS",
        ),
        (
            "[[fixed-register-images]]\nname = \"start_pulse\"\nregister = \"PULSE0.CONTROL\"\nvalue = 1\nwhole-word = true\nsources = [\"SRC_DRIVER\"]\n",
            "start_pulse",
        ),
    ] {
        let error = refusal(&[(
            "\n[[partitions]]\nname = \"PulsePeripherals\"",
            &format!("\n{row}\n[[partitions]]\nname = \"PulsePeripherals\""),
        )]);
        assert!(error.contains(named), "{error}");
    }
}

/// `form` stated in the unit's facts.
fn with_form(form: &str) -> (&'static str, String) {
    (
        "[[divisions]]\nname = \"Counter\"",
        format!("{form}sources = [\"PULSE_MANUAL\"]\n\n[[divisions]]\nname = \"Counter\""),
    )
}

#[test]
fn a_unit_s_forms_pass_the_policy_s_checks_at_each_instance() {
    let start =
        "[[sequences]]\nname = \"start_pulse\"\nsteps = [{ register = \"CONTROL\", value = 1 }]\n";
    let (from, to) = with_form(start);
    let rust = with_unit(&[(from, &to)]).expect("a whole word's store is a form");
    assert!(
        !rust.contains("start_pulse"),
        "the method is the unit's crate's"
    );
    for (form, reason) in [
        (
            "[[narrowings]]\nname = \"set_go_low_bits\"\nfield = \"CONTROL.GO\"\nvalue = \"u8\"\narithmetic = \"symmetric-saturation\"\ndescription = \"A clamp.\"\n",
            "does not fit the 1-bit PULSE0.CONTROL.GO",
        ),
        (
            "[[narrowings]]\nname = \"set_ended_low_bits\"\nfield = \"STATUS.ENDED\"\nvalue = \"u8\"\narithmetic = \"low-bits\"\ndescription = \"A cut.\"\n",
            "STATUS.ENDED",
        ),
    ] {
        let (from, to) = with_form(form);
        let error = refusal(&[(from, &to)]);
        assert!(error.contains(reason), "{error}");
    }
}

/// A write from zero beside the vendor's fixed ones is a form of a unit as of a chip's policy, and passes the same
/// checks at each instance.
#[test]
fn a_unit_s_write_from_zero_beside_fixed_ones_is_checked_as_the_policy_s() {
    let write = |ones: &str| {
        with_form(&format!(
            "[[zero-based-field-writes]]\nname = \"publish_go\"\nfields = [\"CONTROL.GO\"]\nwhole-word-bits = {{ value = {ones}, sources = [\"PULSE_MANUAL\"] }}\n"
        ))
    };
    let (from, to) = write("0x80");
    with_unit(&[(from, &to)]).expect("ones of no field stand beside the fields");
    for ones in ["0x0", "0x1"] {
        let (from, to) = write(ones);
        let error = refusal(&[(from, &to)]);
        assert!(error.contains("outside its fields"), "{ones}: {error}");
    }
}

/// A store over a word that is only observed is refused where the division is
/// taken, and not checked where it is nobody's.
#[test]
fn a_form_of_a_division_nobody_takes_is_not_checked_there() {
    let observed = ("class = \"plain\"", "class = \"read-observed\"");
    let (from, to) = with_form(
        "[[sequences]]\nname = \"start_pulse\"\nsteps = [{ register = \"CONTROL\", value = 1 }]\n",
    );
    let error = refusal(&[observed, (from, &to)]);
    assert!(
        error.contains("nothing writes a read-observed word"),
        "{error}"
    );
    let counter = "[[partitions.parts]]\nname = \"Counter0\"\ninstance = \"PULSE0\"\ndivision = \"Counter\"\n\n";
    with_unit(&[observed, (from, &to), (counter, "")]).expect("the counter is nobody's");
}

#[test]
fn a_unit_lies_in_its_vendor_s_directory_and_its_type_is_one() {
    let wrong = try_render(&[(
        "chip.toml",
        "layouts = [",
        "units = [\"blocks/pulse\"]\nlayouts = [",
    )])
    .expect_err("a unit elsewhere is refused");
    assert!(wrong.contains("ip/<vendor>/<unit>"), "{wrong}");
    let twice = refusal(&[("name = \"PULSE\"", "name = \"COUNTER\"")]);
    assert!(twice.contains("type COUNTER"), "{twice}");
    let unread = refusal(&[("registers = [\"CONTROL\"]", "registers = [\"CONTROLS\"]")]);
    assert!(
        unread.contains(DIRECTORY) && unread.contains("CONTROLS is no register"),
        "{unread}"
    );
}

/// The unit as a block that each of two harts has its own of, its counter's word a byte array that every context
/// stores, and one instance of it. `beside` is applied to the chip's own files.
fn of_each_hart(edits: &[(&str, &str)]) -> Result<String, String> {
    let mut of_each = vec![
        ("[inputs]", "hart-local = true\n\n[inputs]"),
        (
            "name = \"CONTROL\"\noffset = 0x0\n",
            "name = \"PENDING%s\"\noffset = 0x0\nwidth = 8\ndim = { count = 2, stride = 1 }\n",
        ),
        (
            "registers = [\"CONTROL\"]",
            "registers = [\"PENDING%s\"]\nshared = true",
        ),
        (
            "[[divisions]]\nname = \"FirstInterrupt\"",
            "[[images]]\nname = \"pend\"\nregister = \"PENDING%s\"\nvalue = 1\nsources = [\"PULSE_MANUAL\"]\n\n[[divisions]]\nname = \"FirstInterrupt\"",
        ),
        (
            "extent = { size = 0x100 }\nsources = [\"SRC_HEADER\"]\nclocks = [{ role = \"count\", field = \"RADIO0.RAD_ENABLE.RX\", sources = [\"SRC_HEADER\"] }]",
            "extent = { size = 0x100 }\nsources = [\"SRC_HEADER\"]\nhart-local = { sources = [\"SRC_HEADER\"] }\nclocks = [{ role = \"count0\", field = \"RADIO0.RAD_ENABLE.RX\", sources = [\"SRC_HEADER\"] }, { role = \"count1\", field = \"RADIO1.RAD_CONFIG.RAD_ENABLE\", sources = [\"SRC_HEADER\"] }]",
        ),
    ];
    of_each.extend_from_slice(edits);
    let mut texts = texts(&of_each);
    // One instance: the second's rows go.
    let from = texts[2].find("[[instances]]\nname = \"PULSE1\"").unwrap();
    let to = texts[2].find("[[interrupts]]").unwrap();
    texts[2].replace_range(from..to, "");
    let from = texts[2]
        .find("[[interrupts]]\nname = \"PULSE1_FIRST\"")
        .unwrap();
    let to = texts[2].find("[[unbound-interrupts]]").unwrap();
    texts[2].replace_range(from..to, "");
    let from = texts[3]
        .find("[[partitions.parts]]\nname = \"First1\"")
        .unwrap();
    let to = texts[3].rfind("[[partitions]]").unwrap();
    texts[3].replace_range(from..to, "");
    let platform = crate::synthetic::platform(2);
    rendered_beside(
        &texts,
        &[
            ("chip.toml", "count = 7", "count = 5"),
            ("platform.toml", "", &platform),
        ],
    )
}

#[test]
fn a_unit_s_block_of_each_hart_is_claimed_once_a_hart_and_each_part_says_its_hart() {
    let rust = of_each_hart(&[]).unwrap();
    let module = "oer_ip_vendor_pulse_block::registers";
    for (member, division) in [
        ("counter0", "Counter"),
        ("first0", "FirstInterrupt"),
        ("second0", "SecondInterrupt"),
    ] {
        let place = "oer_portable_machine_mmio::At<super::instances::Pulse0>";
        let tuple = format!(
            "pub {member}: ({module}::{division}<0, {place}>, {module}::{division}<1, {place}>,),"
        );
        assert!(rust.contains(&tuple), "{tuple}\n{rust}");
    }
    let claims = rust
        .lines()
        .find(|line| line.starts_with("pub type Claims"))
        .unwrap();
    assert_eq!(claims.matches("CounterWords>").count(), 2, "{claims}");
    // A check a hart, each with that hart's copy once.
    let checks = rust
        .split("check::disjoint_blocks(")
        .skip(1)
        .map(|check| {
            check
                .matches("registers::CounterWords as oer_portable_machine_mmio::Registers>::WORDS")
                .count()
        })
        .collect::<Vec<_>>();
    assert_eq!(checks, [1, 1]);
}

#[test]
fn an_instance_is_each_hart_s_own_where_its_unit_is_and_binds_a_role_once_a_hart() {
    let said = of_each_hart(&[("hart-local = { sources = [\"SRC_HEADER\"] }\n", "")]).unwrap_err();
    assert!(
        said.contains("is every hart's, and each hart has its own of PULSE"),
        "{said}"
    );
    let said = of_each_hart(&[("hart-local = true\n", "")]).unwrap_err();
    assert!(
        said.contains("a block that each hart has its own of"),
        "{said}"
    );
    let said = of_each_hart(&[("role = \"count1\"", "role = \"count\"")]).unwrap_err();
    assert!(
        said.contains("binds the clock count, which PULSE does not ask for"),
        "{said}"
    );
    let second = ", { role = \"count1\", field = \"RADIO1.RAD_CONFIG.RAD_ENABLE\", sources = [\"SRC_HEADER\"] }";
    let said = of_each_hart(&[(second, "")]).unwrap_err();
    assert!(
        said.contains("leaves the clock count1 of PULSE unbound"),
        "{said}"
    );
}

/// The chip's root and policy cite a unit's record by its ID. A record has one
/// place: a copy in the chip's evidence is refused, and two units hold one
/// record with one text.
#[test]
fn the_chip_cites_a_unit_s_record_and_holds_no_copy_of_it() {
    rendered_beside(
        &texts(&[("sources = [\"SRC_HEADER\"]", "sources = [\"PULSE_MANUAL\"]")]),
        &[(
            "policy.toml",
            "sources = [\"SRC_DRIVER\"]",
            "sources = [\"PULSE_MANUAL\"]",
        )],
    )
    .expect("the root and the policy cite the unit's manual");

    let held_twice = rendered_beside(
        &texts(&[]),
        &[(
            "evidence.toml",
            "id = \"SRC_HEADER\"",
            "id = \"PULSE_MANUAL\"\ndescription = \"Its manual.\"\n\n[[sources]]\nid = \"SRC_HEADER\"",
        )],
    )
    .expect_err("the chip's copy of a unit's record is refused");
    assert!(
        held_twice.contains("PULSE_MANUAL") && held_twice.contains("so does the chip's evidence"),
        "{held_twice}"
    );

    // A second unit of the same facts under another name, with its copy of the record.
    let beside = |sources: &str| {
        let second = "ip/vendor/second/facts";
        let units = format!("units = [\"{DIRECTORY}\"");
        let both = format!("units = [\"ip/vendor/second\", \"{DIRECTORY}\"");
        rendered_beside(
            &texts(&[]),
            &[
                ("chip.toml", &units, &both),
                (
                    &format!("{second}/type.toml"),
                    "",
                    &TYPE.replacen("name = \"PULSE\"", "name = \"SECOND_PULSE\"", 1),
                ),
                (&format!("{second}/unit.toml"), "", UNIT),
                (&format!("{second}/sources.toml"), "", sources),
                (
                    &format!("{second}/layouts/record.toml"),
                    "",
                    &LAYOUT.replace("PULSE_RECORD", "SECOND_RECORD"),
                ),
            ],
        )
    };
    beside(SOURCES).expect("two units hold one text");
    let two_texts = beside(&SOURCES.replace("Its manual.", "Its other manual."))
        .expect_err("one record with two texts is refused");
    assert!(
        two_texts.contains("PULSE_MANUAL") && two_texts.contains("two texts"),
        "{two_texts}"
    );
}

/// A range of the chip's evidence cites a unit's record, and none that nobody
/// holds.
#[test]
fn a_range_cites_what_the_chip_or_its_units_hold() {
    let range = |id: &str| {
        rendered_beside(
            &texts(&[]),
            &[(
                "evidence.toml",
                "[[sources]]",
                &format!(
                    "[[ranges]]\nname = \"PULSES\"\nstart = 0x60008000\nend-exclusive = 0x60009000\nsources = [\"{id}\"]\n\n[[sources]]"
                ),
            )],
        )
    };
    range("PULSE_MANUAL").expect("a unit's record");
    let error = range("NOWHERE").expect_err("a record that nothing holds");
    assert!(
        error.contains("NOWHERE") && error.contains("PULSES"),
        "{error}"
    );
}
