//! Fixed root relations use synthetic types, addresses and evidence only.

use super::*;
use oer_build_registers_model::chip_model::ControlKind;

const CLOCK_TYPE: &str = r#"
[type]
name = "CLOCK"
description = "Synthetic clock and reset controller."
sources = ["SRC_HEADER"]
[review]
sources = ["SRC_HEADER"]
provenance = "imported"
accuracy = "exact"
completeness = "complete"
naming = "vendor"

[[registers]]
name = "CONTROL_%s"
offset = 0x10
dim = { count = 2, stride = 4 }
[[registers.fields]]
name = "GATE"
bits = "0"
class = "plain"
values = [{ name = "OFF", value = 0 }, { name = "ON", value = 1 }]
[[registers.fields]]
name = "RESET"
bits = "1"
class = "plain"
values = [{ name = "OFF", value = 0 }, { name = "ON", value = 1 }]
[[registers.fields]]
name = "SELECT"
bits = "3:2"
class = "plain"
[[registers.fields]]
name = "STATUS"
bits = "4"
class = "read-only"
[[registers.fields]]
name = "ACK"
bits = "5"
class = "write-one-to-clear"

[[groups]]
name = "BANK%s"
offset = 0
count = 2
stride = 4
[[groups.registers]]
name = "CONFIG"
offset = 0
[[groups.registers.fields]]
name = "GATE"
bits = "0"
class = "plain"
values = [{ name = "OFF", value = 0 }, { name = "ON", value = 1 }]
"#;

const RELATIONS: &str = r#"
[[instances]]
name = "CR"
type = "CLOCK"
base = 0x6000b000
extent = { size = 0x20 }
sources = ["SRC_BASE"]

[[shared-controls]]
name = "COMMON_GATE"
field = "CR.CONTROL_1.GATE"
instances = ["TIMG0", "TIMG1"]
sources = ["SRC_HEADER"]
[[shared-controls]]
name = "COMMON_RESET"
field = "CR.CONTROL_1.RESET"
instances = ["TIMG0", "TIMG1"]
sources = ["SRC_HEADER"]
[[shared-controls]]
name = "COMMON_MUX"
field = "CR.CONTROL_1.SELECT"
instances = ["TIMG0", "TIMG1"]
sources = ["SRC_HEADER"]

[[gate-groups]]
name = "VENDOR_PAIR"
fields = ["CR.CONTROL_1.GATE", "CR.BANK1.CONFIG.GATE"]
sources = ["SRC_HEADER"]

[[clock-sources]]
name = "OSC"
sources = ["SRC_HEADER"]
[[clock-sources]]
name = "DIVIDED"
parent = "OSC"
frequency-hz = 32000
sources = ["SRC_HEADER"]
"#;

const LINKS: &str = r#"
clocks = [{ role = "bus", field = "CR.CONTROL_1.GATE", sources = ["SRC_HEADER"] }]
resets = [{ role = "group", field = "CR.CONTROL_1.RESET", sources = ["SRC_HEADER"] }]
muxes = [{ role = "timer", field = "CR.CONTROL_1.SELECT", inputs = { 0 = "OSC", 2 = "DIVIDED" }, sources = ["SRC_HEADER"] }]
"#;

fn fixture() -> TestResult<Fixture> {
    let fixture = Fixture::new()?;
    fixture.write("types/clock.toml", CLOCK_TYPE)?;
    fixture.edit(
        "root.toml",
        "\"types/ble.toml\"",
        "\"types/ble.toml\", \"types/clock.toml\"",
    )?;
    for instance in ["TIMG0", "TIMG1"] {
        let name = format!("name = \"{instance}\"\n");
        fixture.edit("root.toml", &name, &format!("{name}{LINKS}"))?;
    }
    let root = fixture.read("root.toml")?;
    fixture.write("root.toml", &format!("{root}{RELATIONS}"))?;
    Ok(fixture)
}

#[test]
fn exposes_fixed_links_groups_sources_and_expanded_field_locations() -> TestResult {
    let model = fixture()?.load()?;
    assert_eq!(model.controls().len(), 6);
    for link in model.controls() {
        let (register, _) = link.field.identity.rsplit_once('.').ok_or("no register")?;
        assert_eq!(link.field.address, mmio(&model, register)?);
        let field = model.field(&link.field.identity).ok_or("no linked field")?;
        assert_eq!(
            (link.field.low, link.field.width, link.field.class),
            (field.low, field.width, field.class)
        );
        assert_eq!(link.sources, ["SRC_HEADER"]);
    }
    let mux = model
        .controls()
        .iter()
        .find(|link| link.kind == ControlKind::Mux)
        .ok_or("no mux")?;
    assert_eq!(mux.instance, "TIMG0");
    assert_eq!(mux.role, "timer");
    assert_eq!(mux.field.identity, "CR.CONTROL_1.SELECT");
    assert_eq!(
        mux.inputs
            .iter()
            .map(|(number, name)| (*number, name.as_str()))
            .collect::<Vec<_>>(),
        [(0, "OSC"), (2, "DIVIDED")]
    );
    assert_eq!(model.shared_controls().len(), 3);
    assert_eq!(model.shared_controls()[0].instances, ["TIMG0", "TIMG1"]);
    let group = &model.gate_groups()[0];
    assert_eq!(group.name, "VENDOR_PAIR");
    assert_eq!(group.fields[1].identity, "CR.BANK1.CONFIG.GATE");
    assert_eq!(group.fields[1].address, mmio(&model, "CR.BANK1.CONFIG")?);
    assert_eq!(group.sources, ["SRC_HEADER"]);
    assert_eq!(model.clock_sources()[0].frequency_hz, None);
    assert_eq!(model.clock_sources()[1].parent.as_deref(), Some("OSC"));
    assert_eq!(model.clock_sources()[1].frequency_hz, Some(32000));
    assert_eq!(model.interrupt_sources().count, 30);
    assert_eq!(
        model.interrupts().len() + model.unbound_interrupts().len(),
        30
    );
    assert_eq!(
        model.unbound_interrupts()[0].reason,
        "No owner in the synthetic fixture."
    );
    Ok(())
}

macro_rules! rejects_control {
    ($name:ident, $path:expr, $from:expr, $to:expr, $kind:pat) => {
        #[test]
        fn $name() -> TestResult {
            let fixture = fixture()?;
            fixture.edit($path, $from, $to)?;
            let error = fixture.rejection()?;
            assert!(matches!(error.kind, $kind), "{error}");
            assert!(error.path.ends_with("root.toml"), "{error}");
            Ok(())
        }
    };
}

rejects_control!(
    missing_field,
    "root.toml",
    "field = \"CR.CONTROL_1.GATE\"",
    "field = \"CR.CONTROL_1.NOPE\"",
    ErrorKind::UnknownField(_)
);
rejects_control!(
    template_is_not_a_field_identity,
    "root.toml",
    "field = \"CR.CONTROL_1.GATE\"",
    "field = \"CR.CONTROL_%s.GATE\"",
    ErrorKind::UnknownField(_)
);
rejects_control!(
    analog_field_is_not_a_mmio_control,
    "root.toml",
    "field = \"CR.CONTROL_1.GATE\"",
    "field = \"BBPLL.OC_DIV.DIV\"",
    ErrorKind::UnknownField(_)
);
rejects_control!(
    implicit_shared_gate,
    "root.toml",
    "[[shared-controls]]\nname = \"COMMON_GATE\"\nfield = \"CR.CONTROL_1.GATE\"\ninstances = [\"TIMG0\", \"TIMG1\"]\nsources = [\"SRC_HEADER\"]",
    "",
    ErrorKind::SharedControl(_)
);
rejects_control!(
    implicit_shared_reset,
    "root.toml",
    "[[shared-controls]]\nname = \"COMMON_RESET\"\nfield = \"CR.CONTROL_1.RESET\"\ninstances = [\"TIMG0\", \"TIMG1\"]\nsources = [\"SRC_HEADER\"]",
    "",
    ErrorKind::SharedControl(_)
);
rejects_control!(
    implicit_shared_mux,
    "root.toml",
    "[[shared-controls]]\nname = \"COMMON_MUX\"\nfield = \"CR.CONTROL_1.SELECT\"\ninstances = [\"TIMG0\", \"TIMG1\"]\nsources = [\"SRC_HEADER\"]",
    "",
    ErrorKind::SharedControl(_)
);
rejects_control!(
    shared_with_one_user,
    "root.toml",
    "instances = [\"TIMG0\", \"TIMG1\"]",
    "instances = [\"TIMG0\"]",
    ErrorKind::SharedControl(_)
);
rejects_control!(
    shared_with_duplicate_user,
    "root.toml",
    "instances = [\"TIMG0\", \"TIMG1\"]",
    "instances = [\"TIMG0\", \"TIMG0\"]",
    ErrorKind::SharedControl(_)
);
rejects_control!(
    shared_unknown_user,
    "root.toml",
    "instances = [\"TIMG0\", \"TIMG1\"]",
    "instances = [\"TIMG0\", \"NOPE\"]",
    ErrorKind::UnknownInstance(_)
);
rejects_control!(
    shared_users_must_match,
    "root.toml",
    "instances = [\"TIMG0\", \"TIMG1\"]",
    "instances = [\"TIMG0\", \"CR\"]",
    ErrorKind::SharedControl(_)
);
rejects_control!(
    gate_class,
    "root.toml",
    "field = \"CR.CONTROL_1.GATE\"",
    "field = \"CR.CONTROL_1.ACK\"",
    ErrorKind::ControlField {
        kind: "clock gate",
        ..
    }
);
rejects_control!(
    reset_class,
    "root.toml",
    "field = \"CR.CONTROL_1.RESET\"",
    "field = \"CR.CONTROL_1.STATUS\"",
    ErrorKind::ControlField { kind: "reset", .. }
);
#[test]
fn resets_accept_write_only_and_write_trigger_pulses() -> TestResult {
    for (class, expected) in [
        ("write-only", FieldClass::WriteOnly),
        ("write-trigger", FieldClass::WriteTrigger),
    ] {
        let fixture = fixture()?;
        fixture.edit(
            "types/clock.toml",
            "name = \"RESET\"\nbits = \"1\"\nclass = \"plain\"",
            &format!("name = \"RESET\"\nbits = \"1\"\nclass = \"{class}\""),
        )?;
        let model = fixture.load()?;
        let resets = model
            .controls()
            .iter()
            .filter(|link| link.kind == ControlKind::Reset)
            .collect::<Vec<_>>();
        assert_eq!(resets.len(), 2);
        assert!(resets.iter().all(|link| link.field.class == expected));
        assert!(model.shared_controls().iter().any(|control| {
            control.field == "CR.CONTROL_1.RESET" && control.instances == ["TIMG0", "TIMG1"]
        }));
    }
    Ok(())
}

#[test]
fn clocks_and_muxes_reject_write_only_and_write_trigger_fields() -> TestResult {
    for class in ["write-only", "write-trigger"] {
        for (field, bits, kind) in [("GATE", "0", "clock gate"), ("SELECT", "3:2", "mux")] {
            let fixture = fixture()?;
            fixture.edit(
                "types/clock.toml",
                &format!("name = \"{field}\"\nbits = \"{bits}\"\nclass = \"plain\""),
                &format!("name = \"{field}\"\nbits = \"{bits}\"\nclass = \"{class}\""),
            )?;
            let error = fixture.rejection()?;
            assert!(
                matches!(error.kind, ErrorKind::ControlField { kind: actual, .. } if actual == kind),
                "{error}"
            );
        }
    }
    Ok(())
}

rejects_control!(
    reset_rejects_write_one_to_clear,
    "root.toml",
    "field = \"CR.CONTROL_1.RESET\"",
    "field = \"CR.CONTROL_1.ACK\"",
    ErrorKind::ControlField { kind: "reset", .. }
);

rejects_control!(
    gate_width,
    "root.toml",
    "field = \"CR.CONTROL_1.GATE\"",
    "field = \"CR.CONTROL_0.SELECT\"",
    ErrorKind::ControlField {
        kind: "clock gate",
        ..
    }
);
rejects_control!(
    reset_width,
    "root.toml",
    "field = \"CR.CONTROL_1.RESET\"",
    "field = \"CR.CONTROL_0.SELECT\"",
    ErrorKind::ControlField { kind: "reset", .. }
);
rejects_control!(
    mux_class,
    "root.toml",
    "field = \"CR.CONTROL_1.SELECT\"",
    "field = \"CR.CONTROL_1.STATUS\"",
    ErrorKind::ControlField { kind: "mux", .. }
);
rejects_control!(
    mux_encoding_width,
    "root.toml",
    "2 = \"DIVIDED\"",
    "4 = \"DIVIDED\"",
    ErrorKind::Control(_)
);
rejects_control!(
    mux_encoding_canonical,
    "root.toml",
    "2 = \"DIVIDED\"",
    "02 = \"DIVIDED\"",
    ErrorKind::Control(_)
);
rejects_control!(
    mux_empty_inputs,
    "root.toml",
    "inputs = { 0 = \"OSC\", 2 = \"DIVIDED\" }",
    "inputs = {}",
    ErrorKind::Control(_)
);
rejects_control!(
    mux_unknown_input,
    "root.toml",
    "2 = \"DIVIDED\"",
    "2 = \"NOPE\"",
    ErrorKind::ClockSource(_)
);
rejects_control!(
    mux_maps_disagree,
    "root.toml",
    "2 = \"DIVIDED\"",
    "1 = \"DIVIDED\"",
    ErrorKind::Control(_)
);
rejects_control!(
    one_instance_cannot_use_one_field_as_gate_and_reset,
    "root.toml",
    "resets = [{ role = \"group\"",
    "resets = [{ role = \"other\", field = \"CR.CONTROL_1.GATE\", sources = [\"SRC_HEADER\"] }, { role = \"group\"",
    ErrorKind::Control(_)
);
rejects_control!(
    one_instance_cannot_use_one_field_as_gate_and_mux,
    "root.toml",
    "muxes = [{ role = \"timer\"",
    "muxes = [{ role = \"other\", field = \"CR.CONTROL_1.GATE\", inputs = { 1 = \"OSC\" }, sources = [\"SRC_HEADER\"] }, { role = \"timer\"",
    ErrorKind::Control(_)
);
rejects_control!(
    one_instance_cannot_use_one_field_as_reset_and_mux,
    "root.toml",
    "muxes = [{ role = \"timer\"",
    "muxes = [{ role = \"other\", field = \"CR.CONTROL_1.RESET\", inputs = { 1 = \"OSC\" }, sources = [\"SRC_HEADER\"] }, { role = \"timer\"",
    ErrorKind::Control(_)
);

#[test]
fn shared_field_cannot_mix_control_kinds_in_either_instance_order() -> TestResult {
    for (first, second) in [
        ("clocks", "resets"),
        ("resets", "clocks"),
        ("clocks", "muxes"),
        ("muxes", "clocks"),
        ("resets", "muxes"),
        ("muxes", "resets"),
    ] {
        let fixture = fixture()?;
        for (instance, list) in [("TIMG0", first), ("TIMG1", second)] {
            let inputs = if list == "muxes" {
                ", inputs = { 1 = \"OSC\" }"
            } else {
                ""
            };
            let links = LINKS.replacen(
                &format!("{list} = ["),
                &format!("{list} = [{{ role = \"other\", field = \"CR.CONTROL_0.GATE\", sources = [\"SRC_HEADER\"]{inputs} }}, "),
                1,
            );
            fixture.edit(
                "root.toml",
                &format!("name = \"{instance}\"\n{LINKS}"),
                &format!("name = \"{instance}\"\n{links}"),
            )?;
        }
        let root = fixture.read("root.toml")?;
        fixture.write(
            "root.toml",
            &format!("{root}\n[[shared-controls]]\nname = \"MIXED\"\nfield = \"CR.CONTROL_0.GATE\"\ninstances = [\"TIMG0\", \"TIMG1\"]\nsources = [\"SRC_HEADER\"]\n"),
        )?;
        let error = fixture.rejection()?;
        assert!(
            matches!(error.kind, ErrorKind::Control(_)),
            "{first}/{second}: {error}"
        );
        assert!(error.entity.starts_with("TIMG1."), "{error}");
        assert!(error.path.ends_with("root.toml"), "{error}");
    }
    Ok(())
}

#[test]
fn instance_controls_cannot_reference_their_own_block() -> TestResult {
    for list in ["clocks", "resets", "muxes"] {
        for field in ["CR.CONTROL_0.GATE", "CR.BANK0.CONFIG.GATE"] {
            let fixture = fixture()?;
            let inputs = if list == "muxes" {
                ", inputs = { 1 = \"OSC\" }"
            } else {
                ""
            };
            fixture.edit(
                "root.toml",
                "name = \"CR\"\ntype = \"CLOCK\"\n",
                &format!("name = \"CR\"\ntype = \"CLOCK\"\n{list} = [{{ role = \"self\", field = \"{field}\", sources = [\"SRC_HEADER\"]{inputs} }}]\n"),
            )?;
            let error = fixture.rejection()?;
            assert!(
                matches!(error.kind, ErrorKind::Control(_)),
                "{list}/{field}: {error}"
            );
            assert!(error.entity.starts_with("CR."), "{error}");
            assert!(error.path.ends_with("root.toml"), "{error}");
        }
    }
    Ok(())
}

rejects_control!(
    clock_unknown_parent,
    "root.toml",
    "parent = \"OSC\"",
    "parent = \"NOPE\"",
    ErrorKind::ClockSource(_)
);
rejects_control!(
    clock_parent_cycle,
    "root.toml",
    "name = \"OSC\"",
    "name = \"OSC\"\nparent = \"DIVIDED\"",
    ErrorKind::ClockSource(_)
);
rejects_control!(
    clock_frequency_past_a_word,
    "root.toml",
    "frequency-hz = 32000",
    "frequency-hz = 4294967296",
    ErrorKind::ClockSource(_)
);
rejects_control!(
    clock_zero_frequency,
    "root.toml",
    "frequency-hz = 32000",
    "frequency-hz = 0",
    ErrorKind::ClockSource(_)
);
/// `OSC`, at 96 kHz, and `DIVIDED` behind a gate and a divider of the synthetic block, whose reset
/// value divides by three.
fn divided(hz: u32) -> String {
    format!(
        "[[clock-sources]]\nname = \"OSC\"\nfrequency-hz = 96000\nsources = [\"SRC_HEADER\"]\n\
         [[clock-sources]]\nname = \"DIVIDED\"\nparent = \"OSC\"\nfrequency-hz = {hz}\n\
         gate = \"CR.TREE.OPEN\"\ndivider = \"CR.TREE.DIVISOR\"\nsources = [\"SRC_HEADER\"]\n"
    )
}

/// The fixture with a word of the tree, and `sources` in place of its two clock sources.
fn tree(sources: &str) -> TestResult<Fixture> {
    let fixture = fixture()?;
    let clock = fixture.read("types/clock.toml")?;
    fixture.write(
        "types/clock.toml",
        &format!(
            "{clock}\n[[registers]]\nname = \"TREE\"\noffset = 0x18\ndescription = \"The tree.\"\n\
             reset = {{ value = 0x102 }}\n\
             [[registers.fields]]\nname = \"DIVISOR\"\nbits = \"7:0\"\nclass = \"plain\"\ndescription = \"The divisor less one.\"\n\
             [[registers.fields]]\nname = \"OPEN\"\nbits = \"8\"\nclass = \"plain\"\ndescription = \"The gate.\"\n\
             values = [{{ name = \"CLOSED\", value = 0 }}, {{ name = \"OPENED\", value = 1 }}]\n\
             [[registers.fields]]\nname = \"READY\"\nbits = \"9\"\nclass = \"read-only\"\ndescription = \"It runs.\"\n"
        ),
    )?;
    let root = fixture.read("root.toml")?;
    let at = root.find("[[clock-sources]]").ok_or("no clock sources")?;
    let kept = root.get(..at).ok_or("a boundary")?;
    fixture.write("root.toml", &format!("{kept}{sources}"))?;
    Ok(fixture)
}

/// 96 kHz divided by three.
#[test]
fn a_source_has_its_gate_and_its_divider_and_the_rates_agree() -> TestResult {
    let model = tree(&divided(32_000))?.load()?;
    let clock = &model.clock_sources()[1];
    assert_eq!(clock.gate.as_deref(), Some("CR.TREE.OPEN"));
    assert_eq!(clock.divider.as_deref(), Some("CR.TREE.DIVISOR"));
    Ok(())
}

#[test]
fn a_source_s_gate_and_divider_are_refused_where_they_say_what_is_not() -> TestResult {
    let good = divided(32_000);
    let second = good
        .split_once("[[clock-sources]]\nname = \"DIVIDED\"")
        .map(|(_, rest)| format!("[[clock-sources]]\nname = \"AGAIN\"{rest}"))
        .ok_or("the second source")?;
    let twice = "is linked already";
    for (sources, says) in [
        (divided(48_000), "divided by 3"),
        (good.replace("= 96000", "= 64000"), "divided by 3"),
        (good.replace("parent = \"OSC\"\n", ""), "needs the parent"),
        (
            good.replace("CR.TREE.DIVISOR", "CR.TREE.READY"),
            "is a plain one",
        ),
        (
            good.replace("CR.TREE.DIVISOR", "CR.CONTROL_1.SELECT"),
            "is linked as a mux",
        ),
        (
            good.replace("CR.TREE.DIVISOR", "CR.TREE.OPEN"),
            "is linked as a clock gate",
        ),
        (good.replace("CR.TREE.OPEN", "CR.CONTROL_1.GATE"), twice),
        (format!("{good}{second}"), twice),
        (
            format!("{good}{}", second.replace("gate = \"CR.TREE.OPEN\"\n", "")),
            "divides another source",
        ),
    ] {
        let error = tree(&sources)?.rejection()?;
        assert!(matches!(error.kind, ErrorKind::ClockSource(_)), "{error}");
        assert!(error.to_string().contains(says), "{says}: {error}");
    }
    for field in ["CR.TREE.NONE", "CR.NONE.DIVISOR"] {
        let error = tree(&good.replace("CR.TREE.DIVISOR", field))?.rejection()?;
        assert!(matches!(error.kind, ErrorKind::UnknownField(_)), "{error}");
    }
    Ok(())
}

rejects_control!(
    group_empty,
    "root.toml",
    "fields = [\"CR.CONTROL_1.GATE\", \"CR.BANK1.CONFIG.GATE\"]",
    "fields = []",
    ErrorKind::GateGroup(_)
);
rejects_control!(
    group_duplicate_field,
    "root.toml",
    "fields = [\"CR.CONTROL_1.GATE\", \"CR.BANK1.CONFIG.GATE\"]",
    "fields = [\"CR.CONTROL_1.GATE\", \"CR.CONTROL_1.GATE\"]",
    ErrorKind::GateGroup(_)
);
rejects_control!(
    group_missing_field,
    "root.toml",
    "\"CR.BANK1.CONFIG.GATE\"",
    "\"CR.BANK2.CONFIG.GATE\"",
    ErrorKind::UnknownField(_)
);
rejects_control!(
    group_class,
    "root.toml",
    "\"CR.BANK1.CONFIG.GATE\"",
    "\"CR.CONTROL_1.STATUS\"",
    ErrorKind::ControlField { .. }
);
rejects_control!(
    gate_group_cannot_contain_a_reset,
    "root.toml",
    "\"CR.BANK1.CONFIG.GATE\"",
    "\"CR.CONTROL_1.RESET\"",
    ErrorKind::GateGroup(_)
);

#[test]
fn gate_group_cannot_contain_a_one_bit_mux() -> TestResult {
    let fixture = fixture()?;
    fixture.edit(
        "root.toml",
        "muxes = [{ role = \"timer\"",
        "muxes = [{ role = \"other\", field = \"CR.CONTROL_0.GATE\", inputs = { 1 = \"OSC\" }, sources = [\"SRC_HEADER\"] }, { role = \"timer\"",
    )?;
    fixture.edit(
        "root.toml",
        "\"CR.BANK1.CONFIG.GATE\"",
        "\"CR.CONTROL_0.GATE\"",
    )?;
    let error = fixture.rejection()?;
    assert!(matches!(error.kind, ErrorKind::GateGroup(_)), "{error}");
    assert_eq!(error.entity, "VENDOR_PAIR");
    assert!(error.path.ends_with("root.toml"), "{error}");
    Ok(())
}

rejects_control!(
    unbound_duplicate_number,
    "root.toml",
    "source = 1\nname = \"UNBOUND_1\"",
    "source = 0\nname = \"UNBOUND_1\"",
    ErrorKind::DuplicateSourceNumber(0)
);
rejects_control!(
    unbound_bound_overlap,
    "root.toml",
    "source = 0\nname = \"UNBOUND_0\"",
    "source = 10\nname = \"UNBOUND_0\"",
    ErrorKind::DuplicateSourceNumber(10)
);
rejects_control!(
    unbound_duplicate_name,
    "root.toml",
    "name = \"UNBOUND_1\"",
    "name = \"UNBOUND_0\"",
    ErrorKind::Type(mmio::ErrorKind::Duplicate(_))
);
rejects_control!(
    unbound_bound_name_overlap,
    "root.toml",
    "name = \"UNBOUND_0\"",
    "name = \"TG0_T0\"",
    ErrorKind::Type(mmio::ErrorKind::Duplicate(_))
);
rejects_control!(
    unbound_blank_reason,
    "root.toml",
    "reason = \"No owner in the synthetic fixture.\"",
    "reason = \" \"",
    ErrorKind::InterruptCoverage(_)
);
rejects_control!(
    unbound_missing_source,
    "root.toml",
    "[[unbound-interrupts]]\nsource = 0\nname = \"UNBOUND_0\"\nreason = \"No owner in the synthetic fixture.\"\nsources = [\"SRC_HEADER\"]",
    "",
    ErrorKind::MissingInterruptSource(0)
);
rejects_control!(
    bound_outside_source_range,
    "root.toml",
    "count = 30",
    "count = 29",
    ErrorKind::InterruptCoverage(_)
);
rejects_control!(
    unbound_outside_source_range,
    "root.toml",
    "source = 0\nname = \"UNBOUND_0\"",
    "source = 30\nname = \"UNBOUND_0\"",
    ErrorKind::InterruptCoverage(_)
);
rejects_control!(
    source_count_overflow,
    "root.toml",
    "count = 30",
    "count = 65537",
    ErrorKind::InterruptCoverage(_)
);
rejects_control!(
    link_empty_sources,
    "root.toml",
    "field = \"CR.CONTROL_1.GATE\", sources = [\"SRC_HEADER\"]",
    "field = \"CR.CONTROL_1.GATE\", sources = []",
    ErrorKind::Type(mmio::ErrorKind::InvalidSources)
);
rejects_control!(
    root_rejects_power_domains,
    "root.toml",
    "chip = \"testchip\"",
    "chip = \"testchip\"\npower-domains = []",
    ErrorKind::Type(mmio::ErrorKind::Parse(_))
);
rejects_control!(
    instance_rejects_parents,
    "root.toml",
    "name = \"TIMG0\"",
    "name = \"TIMG0\"\nparents = [\"MODEM_SUBSYSTEM\"]",
    ErrorKind::Type(mmio::ErrorKind::Parse(_))
);
rejects_control!(
    instance_rejects_ordering,
    "root.toml",
    "name = \"TIMG0\"",
    "name = \"TIMG0\"\nsequence = []",
    ErrorKind::Type(mmio::ErrorKind::Parse(_))
);

rejects_control!(
    shared_duplicate_name,
    "root.toml",
    "name = \"COMMON_RESET\"",
    "name = \"COMMON_GATE\"",
    ErrorKind::SharedControl(_)
);
rejects_control!(
    shared_duplicate_field,
    "root.toml",
    "name = \"COMMON_RESET\"\nfield = \"CR.CONTROL_1.RESET\"",
    "name = \"COMMON_RESET\"\nfield = \"CR.CONTROL_1.GATE\"",
    ErrorKind::SharedControl(_)
);
rejects_control!(
    shared_invalid_name,
    "root.toml",
    "name = \"COMMON_GATE\"",
    "name = \"common-gate\"",
    ErrorKind::Type(mmio::ErrorKind::InvalidName(_))
);
rejects_control!(
    group_invalid_name,
    "root.toml",
    "name = \"VENDOR_PAIR\"",
    "name = \"vendor-pair\"",
    ErrorKind::Type(mmio::ErrorKind::InvalidName(_))
);
rejects_control!(
    group_duplicate_name,
    "root.toml",
    "[[clock-sources]]",
    "[[gate-groups]]\nname = \"VENDOR_PAIR\"\nfields = [\"CR.CONTROL_1.GATE\"]\nsources = [\"SRC_HEADER\"]\n\n[[clock-sources]]",
    ErrorKind::Type(mmio::ErrorKind::Duplicate(_))
);
rejects_control!(
    clock_duplicate_name,
    "root.toml",
    "name = \"DIVIDED\"",
    "name = \"OSC\"",
    ErrorKind::Type(mmio::ErrorKind::Duplicate(_))
);
rejects_control!(
    clock_invalid_name,
    "root.toml",
    "name = \"OSC\"",
    "name = \"osc\"",
    ErrorKind::Type(mmio::ErrorKind::InvalidName(_))
);
rejects_control!(
    invalid_role,
    "root.toml",
    "role = \"bus\"",
    "role = \"Bus\"",
    ErrorKind::Control(_)
);
rejects_control!(
    empty_role,
    "root.toml",
    "role = \"bus\"",
    "role = \"\"",
    ErrorKind::Control(_)
);
rejects_control!(
    duplicate_role,
    "root.toml",
    "clocks = [{ role = \"bus\"",
    "clocks = [{ role = \"bus\", field = \"CR.CONTROL_0.GATE\", sources = [\"SRC_HEADER\"] }, { role = \"bus\"",
    ErrorKind::Control(_)
);

#[test]
fn control_roles_reject_empty_kebab_segments() -> TestResult {
    for original in ["bus", "group", "timer"] {
        for role in ["-", "--x", "a-", "-a", "a--b"] {
            let fixture = fixture()?;
            fixture.edit(
                "root.toml",
                &format!("role = \"{original}\""),
                &format!("role = \"{role}\""),
            )?;
            let error = fixture.rejection()?;
            assert!(
                matches!(error.kind, ErrorKind::Control(_)),
                "{role}: {error}"
            );
            assert!(error.path.ends_with("root.toml"), "{error}");
        }
    }
    Ok(())
}

#[test]
fn control_roles_accept_lowercase_alphanumeric_kebab_segments() -> TestResult {
    for role in ["a", "bus-clock", "bus-2", "48m", "32k", "0", "a1-b2"] {
        let fixture = fixture()?;
        for original in ["bus", "group", "timer"] {
            fixture.edit(
                "root.toml",
                &format!("role = \"{original}\""),
                &format!("role = \"{role}\""),
            )?;
        }
        let model = fixture.load()?;
        assert_eq!(
            model
                .controls()
                .iter()
                .filter(|link| link.role == role)
                .count(),
            3
        );
    }
    Ok(())
}

rejects_control!(
    missing_source_inventory,
    "root.toml",
    "interrupt-sources = { count = 30, sources = [\"SRC_HEADER\"] }",
    "",
    ErrorKind::Type(mmio::ErrorKind::Parse(_))
);

#[test]
fn all_relation_source_lists_are_checked() -> TestResult {
    for (from, entity) in [
        (
            "interrupt-sources = { count = 30, sources = [\"SRC_HEADER\"] }",
            "interrupt-sources",
        ),
        (
            "field = \"CR.CONTROL_1.GATE\", sources = [\"SRC_HEADER\"]",
            "TIMG0.Clock.bus",
        ),
        (
            "field = \"CR.CONTROL_1.RESET\", sources = [\"SRC_HEADER\"]",
            "TIMG0.Reset.group",
        ),
        (
            "inputs = { 0 = \"OSC\", 2 = \"DIVIDED\" }, sources = [\"SRC_HEADER\"]",
            "TIMG0.Mux.timer",
        ),
        (
            "instances = [\"TIMG0\", \"TIMG1\"]\nsources = [\"SRC_HEADER\"]",
            "COMMON_GATE",
        ),
        (
            "fields = [\"CR.CONTROL_1.GATE\", \"CR.BANK1.CONFIG.GATE\"]\nsources = [\"SRC_HEADER\"]",
            "VENDOR_PAIR",
        ),
        ("name = \"OSC\"\nsources = [\"SRC_HEADER\"]", "OSC"),
        (
            "reason = \"No owner in the synthetic fixture.\"\nsources = [\"SRC_HEADER\"]",
            "UNBOUND_0",
        ),
    ] {
        for (sources, expected_unknown) in [
            ("[]", false),
            ("[\"SRC_HEADER\", \"SRC_HEADER\"]", false),
            ("[\"NOPE\"]", true),
        ] {
            let fixture = fixture()?;
            fixture.edit(
                "root.toml",
                from,
                &from.replace("[\"SRC_HEADER\"]", sources),
            )?;
            let error = fixture.rejection()?;
            if expected_unknown {
                assert!(
                    matches!(
                        error.kind,
                        ErrorKind::Type(mmio::ErrorKind::UnknownSource(_))
                    ),
                    "{error}"
                );
            } else {
                assert!(
                    matches!(error.kind, ErrorKind::Type(mmio::ErrorKind::InvalidSources)),
                    "{error}"
                );
            }
            assert_eq!(error.entity, entity);
        }
    }
    Ok(())
}

#[test]
fn empty_interrupt_space_and_no_controls_load_without_inferred_facts() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.write(
        "root.toml",
        r#"
chip = "testchip"
types = []
interrupt-sources = { count = 0, sources = ["SRC_HEADER"] }
"#,
    )?;
    let model = fixture.load()?;
    assert!(model.controls().is_empty());
    assert!(model.shared_controls().is_empty());
    assert!(model.gate_groups().is_empty());
    assert!(model.clock_sources().is_empty());
    assert!(model.interrupts().is_empty());
    assert!(model.unbound_interrupts().is_empty());
    Ok(())
}

#[test]
fn multiple_roles_of_one_instance_are_one_shared_control_user() -> TestResult {
    let fixture = fixture()?;
    fixture.edit(
        "root.toml",
        "clocks = [{ role = \"bus\"",
        "clocks = [{ role = \"other\", field = \"CR.CONTROL_1.GATE\", sources = [\"SRC_HEADER\"] }, { role = \"bus\"",
    )?;
    let model = fixture.load()?;
    let gate = &model.shared_controls()[0];
    assert_eq!(gate.instances, ["TIMG0", "TIMG1"]);
    assert_eq!(
        model
            .controls()
            .iter()
            .filter(|control| control.field.identity == gate.field)
            .count(),
        3
    );
    Ok(())
}

#[test]
fn controls_and_registers_share_the_chip_record_budget() -> TestResult {
    for list in ["clocks", "resets", "muxes"] {
        let fixture = fixture()?;
        fixture.edit(
            "types/ble.toml",
            "name = \"EVENT_STATUS\"\noffset = 0x10",
            "name = \"EVENT_STATUS_%s\"\noffset = 0x10\ndim = { count = 16000, stride = 4 }",
        )?;
        fixture.edit("root.toml", "size = 0x20,", "size = 0x10000,")?;
        fixture.edit("root.toml", "base = 0x6000b000", "base = 0x60020000")?;
        let entries = (0..17000)
            .map(|index| {
                let (field, inputs) = if list == "muxes" {
                    ("SELECT", ", inputs = { 0 = \"OSC\" }")
                } else {
                    ("GATE", "")
                };
                format!(
                    "{{ role = \"role-{index}\", field = \"CR.CONTROL_1.{field}\", sources = [\"SRC_HEADER\"]{inputs} }}"
                )
            })
            .collect::<Vec<_>>()
            .join(",\n");
        let original = LINKS
            .lines()
            .find(|line| line.starts_with(list))
            .ok_or("no list")?;
        fixture.edit("root.toml", original, &format!("{list} = [{entries}]"))?;
        let error = fixture.rejection()?;
        assert!(
            matches!(
                error.kind,
                ErrorKind::Type(mmio::ErrorKind::ExpansionLimit(_))
            ),
            "{error}"
        );
        assert_eq!(error.entity, "TIMG0");
    }
    Ok(())
}

#[test]
fn copied_instance_names_share_the_chip_text_budget() -> TestResult {
    let fixture = fixture()?;
    let name = format!("TIMG_{}", "A".repeat(8192));
    let root = fixture.read("root.toml")?;
    fixture.write("root.toml", &root.replace("TIMG0", &name))?;
    let entries = (0..8192)
        .map(|index| {
            format!("{{ role = \"role-{index}\", field = \"CR.CONTROL_1.GATE\", sources = [\"SRC_HEADER\"] }}")
        })
        .collect::<Vec<_>>()
        .join(",\n");
    fixture.edit(
        "root.toml",
        "clocks = [{ role = \"bus\", field = \"CR.CONTROL_1.GATE\", sources = [\"SRC_HEADER\"] }]",
        &format!("clocks = [{entries}]"),
    )?;
    let error = fixture.rejection()?;
    assert!(
        matches!(
            error.kind,
            ErrorKind::Type(mmio::ErrorKind::ExpansionLimit(_))
        ),
        "{error}"
    );
    assert_eq!(error.entity, name);
    Ok(())
}

#[test]
fn root_relation_collections_are_bounded_before_validation() -> TestResult {
    for (from, to) in [
        (
            "fields = [\"CR.CONTROL_1.GATE\", \"CR.BANK1.CONFIG.GATE\"]",
            format!("fields = [{}]", "\"CR.CONTROL_1.GATE\",".repeat(65536)),
        ),
        (
            "instances = [\"TIMG0\", \"TIMG1\"]",
            format!("instances = [{}]", "\"TIMG0\",".repeat(65536)),
        ),
        (
            "[[clock-sources]]",
            "[[clock-sources]]\nname = \"OSC\"\nsources = [\"SRC_HEADER\"]\n".repeat(65536)
                + "[[clock-sources]]\n",
        ),
        (
            "inputs = { 0 = \"OSC\", 2 = \"DIVIDED\" }",
            format!(
                "inputs = {{ {} }}",
                (0..65536)
                    .map(|index| format!("{index} = \"OSC\""))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        ),
    ] {
        let fixture = fixture()?;
        fixture.edit("root.toml", from, &to)?;
        let error = fixture.rejection()?;
        assert!(
            matches!(
                error.kind,
                ErrorKind::Type(mmio::ErrorKind::ExpansionLimit(_))
            ),
            "{error}"
        );
    }
    Ok(())
}

#[test]
fn full_width_mux_accepts_u32_max_and_rejects_larger_encodings() -> TestResult {
    for encoding in ["4294967295", "4294967296", "18446744073709551616"] {
        let fixture = Fixture::new()?;
        fixture.write(
            "types/clock.toml",
            r#"
[type]
name = "CLOCK"
description = "Synthetic full-width selector."
sources = ["SRC_HEADER"]
[review]
sources = ["SRC_HEADER"]
provenance = "imported"
accuracy = "exact"
completeness = "complete"
naming = "vendor"
[[registers]]
name = "CONTROL"
offset = 0
[[registers.fields]]
name = "SELECT"
bits = "31:0"
class = "plain"
"#,
        )?;
        fixture.write("root.toml", &format!(r#"
chip = "testchip"
types = ["types/clock.toml"]
interrupt-sources = {{ count = 0, sources = ["SRC_HEADER"] }}
[[instances]]
name = "CR"
type = "CLOCK"
base = 0
extent = {{ size = 4 }}
sources = ["SRC_BASE"]
[[instances]]
name = "CLIENT"
type = "CLOCK"
base = 4
extent = {{ size = 4 }}
sources = ["SRC_BASE"]
muxes = [{{ role = "clock", field = "CR.CONTROL.SELECT", inputs = {{ {encoding} = "OSC" }}, sources = ["SRC_HEADER"] }}]
[[clock-sources]]
name = "OSC"
sources = ["SRC_HEADER"]
"#))?;
        if encoding == "4294967295" {
            let model = fixture.load()?;
            assert_eq!(
                model.controls()[0]
                    .inputs
                    .get(&u32::MAX)
                    .map(String::as_str),
                Some("OSC")
            );
        } else {
            let error = fixture.rejection()?;
            assert!(matches!(error.kind, ErrorKind::Control(_)), "{error}");
        }
    }
    Ok(())
}

#[test]
fn maximum_interrupt_source_is_checked_without_truncating_the_range() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.write(
        "root.toml",
        "chip = \"testchip\"\ntypes = []\ninterrupt-sources = { count = 65536, sources = [\"SRC_HEADER\"] }\n",
    )?;
    let error = fixture.rejection()?;
    assert!(
        matches!(error.kind, ErrorKind::MissingInterruptSource(0)),
        "{error}"
    );
    let mut root = fixture.read("root.toml")?;
    for source in 0..65535 {
        root.push_str(&format!("[[unbound-interrupts]]\nsource = {source}\nname = \"IRQ_{source}\"\nreason = \"Synthetic source.\"\nsources = [\"SRC_HEADER\"]\n"));
    }
    fixture.write("root.toml", &root)?;
    let error = fixture.rejection()?;
    assert!(
        matches!(error.kind, ErrorKind::MissingInterruptSource(u16::MAX)),
        "{error}"
    );
    root.push_str("[[unbound-interrupts]]\nsource = 65535\nname = \"IRQ_LAST\"\nreason = \"Synthetic source.\"\nsources = [\"SRC_HEADER\"]\n");
    fixture.write("root.toml", &root)?;
    assert_eq!(fixture.load()?.unbound_interrupts().len(), 65536);
    Ok(())
}

#[test]
fn clock_parent_chains_share_checked_ancestors_and_reject_disconnected_cycles() -> TestResult {
    let fixture = Fixture::new()?;
    let mut root = String::from(
        "chip = \"testchip\"\ntypes = []\ninterrupt-sources = { count = 0, sources = [\"SRC_HEADER\"] }\n",
    );
    for index in 0..1024 {
        root.push_str(&format!("[[clock-sources]]\nname = \"CLOCK_{index}\"\nparent = \"CLOCK_{}\"\nsources = [\"SRC_HEADER\"]\n", index + 1));
    }
    root.push_str("[[clock-sources]]\nname = \"CLOCK_1024\"\nsources = [\"SRC_HEADER\"]\n[[clock-sources]]\nname = \"BRANCH\"\nparent = \"CLOCK_512\"\nsources = [\"SRC_HEADER\"]\n");
    fixture.write("root.toml", &root)?;
    assert_eq!(fixture.load()?.clock_sources().len(), 1026);
    root.push_str(
        "[[clock-sources]]\nname = \"CYCLE\"\nparent = \"CYCLE\"\nsources = [\"SRC_HEADER\"]\n",
    );
    fixture.write("root.toml", &root)?;
    let error = fixture.rejection()?;
    assert!(matches!(error.kind, ErrorKind::ClockSource(_)), "{error}");
    assert_eq!(error.entity, "CYCLE");
    Ok(())
}

/// The fixture whose type says by its dictionaries which fields are gates and which are
/// resets, every one that no instance, no group and no clock source has named as unbound.
fn marked() -> TestResult<Fixture> {
    let fixture = fixture()?;
    let values = "values = [{ name = \"OFF\", value = 0 }, { name = \"ON\", value = 1 }]\n";
    let dictionaries = ["CLOCK_GATE", "RESET"]
        .map(|name| {
            format!(
                "[[dictionaries]]\nname = \"{name}\"\ndescription = \"A line.\"\nwidth = 1\nvalues = [{{ name = \"OFF\", value = 0, sources = [\"SRC_HEADER\"] }}, {{ name = \"ON\", value = 1, sources = [\"SRC_HEADER\"] }}]\nsources = [\"SRC_HEADER\"]\n"
            )
        })
        .concat();
    let text = fixture
        .read("types/clock.toml")?
        .replace(
            &format!("name = \"GATE\"\nbits = \"0\"\nclass = \"plain\"\n{values}"),
            "name = \"GATE\"\nbits = \"0\"\nclass = \"plain\"\nvalues = { dictionary = \"CLOCK_GATE\" }\n",
        )
        .replace(
            &format!("name = \"RESET\"\nbits = \"1\"\nclass = \"plain\"\n{values}"),
            "name = \"RESET\"\nbits = \"1\"\nclass = \"plain\"\nvalues = { dictionary = \"RESET\" }\n",
        )
        .replacen("[[registers]]", &format!("{dictionaries}\n[[registers]]"), 1);
    fixture.write("types/clock.toml", &text)?;
    let unbound = ["CR.CONTROL_0.GATE", "CR.CONTROL_0.RESET", "CR.BANK0.CONFIG.GATE"]
        .map(|field| {
            format!(
                "[[unbound-controls]]\nfield = \"{field}\"\nreason = \"Nobody has it.\"\nsources = [\"SRC_HEADER\"]\n"
            )
        })
        .concat();
    let root = fixture.read("root.toml")?;
    fixture.write("root.toml", &format!("{root}{unbound}"))?;
    Ok(fixture)
}

/// `edits` of the root of [`marked`], and what the refusal says.
fn refused_marked(edits: &[(&str, &str)], says: &str) -> TestResult {
    let fixture = marked()?;
    for (from, to) in edits {
        fixture.edit("root.toml", from, to)?;
    }
    let error = fixture.rejection()?;
    assert!(matches!(error.kind, ErrorKind::Control(_)), "{error}");
    assert!(error.to_string().contains(says), "{error}");
    Ok(())
}

#[test]
fn every_marked_gate_and_reset_is_bound_or_named_as_unbound() -> TestResult {
    marked()?.load()?;
    let row = "[[unbound-controls]]\nfield = \"CR.CONTROL_0.RESET\"\nreason = \"Nobody has it.\"\nsources = [\"SRC_HEADER\"]\n";
    refused_marked(
        &[(row, "")],
        "no instance, no group and no clock source binds",
    )?;
    refused_marked(
        &[(row, &row.replace("Nobody has it.", " "))],
        "a nonblank reason",
    )?;
    refused_marked(&[(row, &row.repeat(2))], "listed twice")?;
    refused_marked(
        &[(
            row,
            &(row.to_owned() + &row.replace("CONTROL_0.RESET", "CONTROL_1.RESET")),
        )],
        "an instance, a group or a clock source has it",
    )?;
    refused_marked(
        &[(
            row,
            &(row.to_owned() + &row.replace("CONTROL_0.RESET", "CONTROL_0.SELECT")),
        )],
        "does not say that it is a gate or a reset",
    )
}

#[test]
fn a_row_of_one_kind_does_not_name_a_field_of_the_other() -> TestResult {
    let links = "clocks = [{ role = \"bus\", field = \"CR.CONTROL_1.GATE\"";
    refused_marked(
        &[(links, &links.replace("CONTROL_1.GATE", "CONTROL_0.RESET"))],
        "its type says RESET",
    )?;
    let links = "resets = [{ role = \"group\", field = \"CR.CONTROL_1.RESET\"";
    refused_marked(
        &[(links, &links.replace("CONTROL_1.RESET", "CONTROL_0.GATE"))],
        "its type says CLOCK_GATE",
    )
}

#[test]
fn a_linked_plain_field_without_named_values_is_refused() -> TestResult {
    let fixture = fixture()?;
    let field = "name = \"RESET\"\nbits = \"1\"\nclass = \"plain\"\n";
    fixture.edit(
        "types/clock.toml",
        &format!(
            "{field}values = [{{ name = \"OFF\", value = 0 }}, {{ name = \"ON\", value = 1 }}]\n"
        ),
        field,
    )?;
    let error = fixture.rejection()?;
    assert!(error.to_string().contains("names no value"), "{error}");
    Ok(())
}

/// The gate that keeps an instance's registers is a clock's, one alone, cited, from a word of the instance on.
#[test]
fn a_gate_that_keeps_the_registers_is_said_once_and_where_they_begin() -> TestResult {
    let gate = "field = \"CR.CONTROL_1.GATE\", sources = [\"SRC_HEADER\"]";
    let behind = |registers: &str| format!("{gate}, registers = {registers}");
    let said = fixture()?;
    said.edit(
        "root.toml",
        gate,
        &behind("{ from = 0x40, sources = [\"SRC_USE\"] }"),
    )?;
    let model = said.load()?;
    let gates: Vec<_> = model
        .instances()
        .iter()
        .flat_map(|instance| instance.clocks.iter().map(move |clock| (instance, clock)))
        .filter_map(|(instance, clock)| Some((instance.name.as_str(), clock.registers.as_ref()?)))
        .map(|(name, behind)| (name, behind.from))
        .collect();
    assert_eq!(gates, [("TIMG0", 0x40)]);

    let reset = "field = \"CR.CONTROL_1.RESET\", sources = [\"SRC_HEADER\"]";
    let registers = "registers = { sources = [\"SRC_USE\"] }";
    for (from, to, says) in [
        (
            gate,
            behind("{ from = 0x1000, sources = [\"SRC_USE\"] }"),
            "inside the instance",
        ),
        (
            gate,
            behind("{ from = 2, sources = [\"SRC_USE\"] }"),
            "at a word",
        ),
        (gate, behind("{ sources = [\"SRC_NOBODY\"] }"), "SRC_NOBODY"),
        (
            reset,
            format!("{reset}, registers = {{ from = 4, sources = [\"SRC_USE\"] }}"),
            "whole",
        ),
        (
            gate,
            format!(
                "{gate}, {registers} }}, {{ role = \"other\", field = \"CR.CONTROL_0.GATE\", \
                 sources = [\"SRC_HEADER\"], {registers}"
            ),
            "one gate alone",
        ),
    ] {
        let fixture = fixture()?;
        fixture.edit("root.toml", from, &to)?;
        let error = fixture.rejection()?;
        assert!(error.to_string().contains(says), "{says}: {error}");
    }
    Ok(())
}

/// A power has the registers of what it feeds, from a word of the instance on, one alone beside the clock's gate. The
/// table says it beside the gate, and it opens nothing: its switch is off as one.
#[test]
fn a_power_that_keeps_the_registers_stands_beside_the_gate() -> TestResult {
    let gate = "field = \"CR.CONTROL_1.GATE\", sources = [\"SRC_HEADER\"] }]";
    let behind = |from: u32| format!("registers = {{ from = {from}, sources = [\"SRC_USE\"] }}");
    let power = |role: &str, from: u32| {
        format!(
            "{{ role = \"{role}\", field = \"CR.BANK0.CONFIG.GATE\", sources = [\"SRC_HEADER\"], {} }}",
            behind(from)
        )
    };
    let gated = gate.replace(" }]", &format!(", {} }}]", behind(0)));
    let with = |rows: &str| -> Result<Fixture, Box<dyn std::error::Error>> {
        let fixture = fixture()?;
        fixture.edit("root.toml", gate, &format!("{gated}\npowers = [{rows}]"))?;
        Ok(fixture)
    };
    let table = oer_build_registers_model::words::render(&with(&power("memories", 0x40))?.load()?);
    let kept = |keeper: &str, field: &str| {
        table.contains(&format!(
            "Gate {{ keeper: ::oer_portable_machine_model::Keeper::{keeper}, control: \
             ::oer_portable_machine_model::Control {{ name: \"{field}\""
        ))
    };
    assert!(kept("Clock", "CR.CONTROL_1.GATE"), "{table}");
    assert!(kept("Power", "CR.BANK0.CONFIG.GATE"), "{table}");
    assert_eq!(table.matches("opens: 0x1").count(), 1);

    let error = with(&power("memories", 0x1000))?.rejection()?;
    assert!(error.to_string().contains("inside the instance"), "{error}");
    let two = format!("{}, {}", power("memories", 0), power("others", 0));
    let error = with(&two)?.rejection()?;
    assert!(error.to_string().contains("one power"), "{error}");
    Ok(())
}

/// A condition is a cited role of its own, up to a word of the instance, and switches nothing: the table has none.
#[test]
fn a_condition_is_said_once_and_up_to_a_word_of_the_instance() -> TestResult {
    let gate = "field = \"CR.CONTROL_1.GATE\", sources = [\"SRC_HEADER\"] }]";
    let row = |role: &str, rest: &str| format!("{{ role = \"{role}\", {rest} }}");
    let with = |rows: &str| -> Result<Fixture, Box<dyn std::error::Error>> {
        let fixture = fixture()?;
        fixture.edit("root.toml", gate, &format!("{gate}\nconditions = [{rows}]"))?;
        Ok(fixture)
    };
    let cited = "sources = [\"SRC_USE\"]";
    let said = with(&row("power-state", &format!("before = 0x40, {cited}")))?.load()?;
    let plain = fixture()?.load()?;
    let words = oer_build_registers_model::words::render;
    assert_eq!(words(&said), words(&plain));

    let twice = format!("{0}, {0}", row("state", cited));
    for (rows, says) in [
        (row("State", cited), "lowercase-kebab"),
        (twice, "once per instance"),
        (row("state", "sources = [\"SRC_NOBODY\"]"), "SRC_NOBODY"),
        (
            row("state", &format!("before = 2, {cited}")),
            "a word inside",
        ),
        (
            row("state", &format!("before = 0, {cited}")),
            "a word inside",
        ),
        (
            row("state", &format!("before = 0x1000, {cited}")),
            "a word inside",
        ),
    ] {
        let error = with(&rows)?.rejection()?;
        assert!(error.to_string().contains(says), "{says}: {error}");
    }
    Ok(())
}

/// The table has a gate and the lines at the block that they keep and erase, and at the word that has them; a word
/// that stands through the reset says so.
#[test]
fn the_journal_s_table_says_what_is_around_a_block() -> TestResult {
    let fixture = fixture()?;
    for (field, from) in [("GATE", "from = 0x10, "), ("RESET", "")] {
        let link = format!("field = \"CR.CONTROL_1.{field}\", sources = [\"SRC_HEADER\"]");
        let said = format!("{link}, registers = {{ {from}sources = [\"SRC_USE\"] }}");
        fixture.edit("root.toml", &link, &said)?;
    }
    let command = "name = \"CMD\"\noffset = 0xa0\n";
    let stands = format!("{command}stands-through-reset = {{ sources = [\"SRC_USE\"] }}\n");
    fixture.edit("types/timg.toml", command, &stands)?;
    let table = oer_build_registers_model::words::render(&fixture.load()?);
    let block = |name: &str| {
        let start = table.find(&format!("BlockFacts {{ name: {name:?}"))?;
        table[start..].split("] }),").next()
    };
    let control = |field: &str, mask: &str| {
        format!(
            "Control {{ name: \"CR.CONTROL_1.{field}\", base: \
             ::oer_portable_values_address_space::Address::new(0x6000b000), offset: \
             ::oer_portable_values_address_space::Offset::new(0x14), mask: {mask} }}"
        )
    };
    let gated = block("TIMG0").ok_or("the block is there")?;
    assert!(gated.contains(&control("GATE", "0x1")), "{gated}");
    assert!(gated.contains("from: ::oer_portable_values_address_space::Offset::new(0x10)"));
    assert!(gated.contains(&control("RESET", "0x2")), "{gated}");
    assert_eq!(gated.matches("stands: true").count(), 1);
    // The other instance shares the gate and the line, and says nothing of its registers.
    let beside = block("TIMG1").ok_or("the block is there")?;
    assert!(beside.contains("gates: &[], lines: &[]"), "{beside}");
    let keeper = block("CR").ok_or("the block is there")?;
    assert!(
        keeper.contains(
            "opens: 0x1, erases: &[::oer_portable_values_address_space::Address::new(0x60008000)]"
        ),
        "{keeper}"
    );
    Ok(())
}
