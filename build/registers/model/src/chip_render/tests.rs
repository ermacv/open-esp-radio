//! The thin PAC renderer on the synthetic chip (`crate::synthetic`): what
//! it renders and what it refuses. The renderings compiled and run on host
//! memory, and the programs no owner may build, are the tests of
//! `oer-build-registers-model-rendered`.

use std::path::Path;

use oer_tools_os_durable::Memory;

use oer_build_registers_shape::{mmio::render::name_prefix, names};

use super::render;
use crate::{
    RegisterEvidenceSet,
    chip_model::ChipModel,
    chip_policy::ChipPolicy,
    synthetic::{self, at},
};

mod units;

/// The synthetic chip, each edit `(path, from, to)` applied.
fn edited(edits: &[(&str, &str, &str)]) -> Memory {
    synthetic::edited(edits).unwrap_or_else(|error| panic!("the fixture is edited: {error}"))
}

/// The synthetic chip as it is.
fn fixture() -> Memory {
    edited(&[])
}

fn load(fs: &Memory) -> (ChipModel, ChipPolicy) {
    synthetic::load(fs).unwrap_or_else(|error| panic!("the fixture loads: {error}"))
}

/// The synthetic chip's blocks, owners and layouts.
fn rendered() -> String {
    rendered_with(&[])
}

/// The edited synthetic chip's rendering.
fn rendered_with(edits: &[(&str, &str, &str)]) -> String {
    synthetic::render(edits).unwrap_or_else(|error| panic!("the edited fixture renders: {error}"))
}

/// The rendering with `edits`, or the first refusal of a loader or of the
/// renderer.
fn try_render<P: AsRef<str>, F: AsRef<str>, T: AsRef<str>>(
    edits: &[(P, F, T)],
) -> Result<String, String> {
    synthetic::render(edits).map_err(|error| error.to_string())
}

/// The fixture with `harts` harts and the instances `local` hart-local,
/// loaded and rendered.
fn hart_local(harts: u32, local: &[&str]) -> Result<String, String> {
    try_render(&synthetic::hart_local(harts, local))
}

/// [`synthetic::pending_bytes`] with `more` edits on top, loaded and
/// rendered.
fn pending_bytes(more: &[(&'static str, &str, &str)]) -> Result<String, String> {
    let mut edits = synthetic::pending_bytes();
    edits.extend(
        more.iter()
            .map(|(path, from, to)| (*path, (*from).to_owned(), (*to).to_owned())),
    );
    try_render(&edits)
}

/// The render error of the fixture with `edits`.
fn rejection(edits: &[(&str, &str, &str)]) -> oer_build_registers_shape::Error {
    let (model, policy) = load(&edited(edits));
    match render(&model, &policy) {
        Ok(_) => panic!("the edited fixture renders"),
        Err(error) => error,
    }
}

#[test]
fn the_fixture_renders_deterministically_without_unsafe() {
    let (model, policy) = load(&fixture());
    let first = render(&model, &policy).expect("the fixture renders");
    let second = render(&model, &policy).expect("the fixture renders again");
    assert_eq!(first, second);
    for forbidden in ["unsafe {", "unsafe fn", "unsafe impl", "assume_owned("] {
        assert!(!first.contains(forbidden), "{forbidden}\n{first}");
    }
    assert!(first.contains("pub mod layouts {"), "{first}");
    // One module per type: the two RADIO instances share it.
    assert_eq!(first.matches("pub mod radio {").count(), 1);
    assert_eq!(first.matches("pub mod config {").count(), 1);
}

#[test]
fn only_the_irreducible_policy_items_render() {
    let rust = rendered();
    for item in [
        "pub fn store_vendor_word(&mut self)",
        "pub fn initialize_vendor_words_word_0060_opaque(&mut self)",
        "pub fn mask_and_clear_events(&mut self)",
        "pub fn sample_radio_events(&self)",
        "pub fn acknowledge_radio_events(",
        "pub fn publish_low(&mut self, low: oer_portable_values_bounded::bits::U32<24>)",
    ] {
        assert!(rust.contains(item), "{item}\n{rust}");
    }
}

/// A record that would render nothing is refused, by its name: a fixed
/// image of fields the word's accessors write, and a zero register write
/// of a word that is not read-observed.
#[test]
fn a_policy_record_that_renders_nothing_is_refused() {
    let plain_image = edited(&[(
        "policy.toml",
        "[[fixed-register-sequences]]",
        "[[fixed-register-images]]\nname = \"set_slow_mode\"\nregister = \"RADIO0.RAD_ENABLE\"\nvalue = 0x00000001\nsources = [\"SRC_DRIVER\"]\n\n[[fixed-register-sequences]]",
    )]);
    let (model, policy) = load(&plain_image);
    let error = render(&model, &policy).expect_err("a plain image renders nothing");
    assert!(error.to_string().contains("set_slow_mode"), "{error}");

    let plain_zero = edited(&[(
        "policy.toml",
        "[[fixed-register-sequences]]",
        "[[zero-register-writes]]\nname = \"clear_command\"\nregister = \"RADIO0.RAD_COMMAND\"\nsources = [\"SRC_DRIVER\"]\n\n[[fixed-register-sequences]]",
    )]);
    let evidence = RegisterEvidenceSet::load_all(&plain_zero, &[at("evidence.toml")])
        .expect("the fixture evidence loads");
    let model = ChipModel::load(
        &plain_zero,
        Path::new(synthetic::DIR),
        &at("chip.toml"),
        &evidence,
        &synthetic::facts_at(&plain_zero, &at("platform.toml")).expect("the fixture facts"),
    )
    .expect("the fixture root loads");
    let error = ChipPolicy::load(&plain_zero, &at("policy.toml"), &model, &evidence)
        .expect_err("a zero write of a plain word renders nothing");
    assert!(error.to_string().contains("clear_command"), "{error}");
}

#[test]
fn names_lose_the_block_prefix() {
    let (model, _) = load(&fixture());
    let radio = model.types().get("RADIO").expect("the RADIO type");
    assert_eq!(name_prefix(radio), "RAD_");
    let etm = model.types().get("ETM").expect("the ETM type");
    assert_eq!(name_prefix(etm), "");
    assert_eq!(names::strip("RAD_CONFIG", "RAD_"), "CONFIG");
    // What would start with a digit or be empty keeps its prefix.
    assert_eq!(names::strip("RAD_32K", "RAD_"), "RAD_32K");
    assert_eq!(names::strip("RAD_", "RAD_"), "RAD_");
    assert_eq!(names::strip("WORD_0060_OPAQUE", "RAD_"), "WORD_0060_OPAQUE");
    let rust = rendered();
    for item in [
        "pub fn modify_config(&mut self, change: impl FnOnce(&mut config::W))",
        "pub fn set_enable(&mut self) -> &mut Self",
        "pub fn clear_enable(&mut self) -> &mut Self",
        "pub fn assign_enable(&mut self, value: bool) -> &mut Self",
        "pub fn read_slot(&self, index: oer_portable_values_bounded::Index<4>) -> slot::R",
        "pub fn read_ch_conf(&self, index: oer_portable_values_bounded::Index<2>) -> ch_conf::R",
        "pub fn read_ch1_cnt(&self) -> ch_cnt::R",
        "pub fn modify_word_0060_opaque(",
    ] {
        assert!(rust.contains(item), "{item}\n{rust}");
    }
}

#[test]
fn observed_words_reject_other_policy_writes_even_in_mixed_words() {
    for sibling in [
        "",
        "\n\n[[registers.fields]]\nname = \"CFG\"\nbits = \"7:4\"\nclass = \"plain\"",
    ] {
        for publication in [
            "[[fixed-register-images]]\nname = \"other_write\"\nregister = \"RADIO0.RAD_VAGUE\"\nvalue = 0\nwhole-word = true\nsources = [\"SRC_DRIVER\"]",
            "[[fixed-register-images]]\nname = \"other_write\"\nregister = \"RADIO0.RAD_VAGUE\"\nvalue = 1\nwhole-word = true\nsources = [\"SRC_DRIVER\"]",
            "[[fixed-register-sequences]]\nname = \"other_write\"\nsteps = [{ register = \"RADIO0.RAD_VAGUE\", value = 0 }]\nsources = [\"SRC_DRIVER\"]",
            "[[field-clear-modifies]]\nname = \"other_write\"\nfield = \"RADIO0.RAD_VAGUE.VAGUE\"\nsources = [\"SRC_DRIVER\"]",
            "[[field-clear-modifies]]\nname = \"other_write\"\nfield = \"RADIO0.RAD_VAGUE.CFG\"\nsources = [\"SRC_DRIVER\"]",
            "[[zero-based-field-writes]]\nname = \"other_write\"\nfields = [\"RADIO0.RAD_VAGUE.CFG\"]\nsources = [\"SRC_DRIVER\"]",
        ] {
            let observed = format!("class = \"read-observed\"{sibling}");
            let policy = format!("chip = \"testchip\"\n\n{publication}");
            let directory = edited(&[
                ("types/radio.toml", "class = \"unknown\"", &observed),
                ("policy.toml", "chip = \"testchip\"", &policy),
            ]);
            let evidence = RegisterEvidenceSet::load_all(&directory, &[at("evidence.toml")])
                .expect("evidence");
            let model = ChipModel::load(
                &directory,
                Path::new(synthetic::DIR),
                &at("chip.toml"),
                &evidence,
                &synthetic::facts_at(&directory, &at("platform.toml")).expect("facts"),
            )
            .expect("model");
            assert!(
                ChipPolicy::load(&directory, &at("policy.toml"), &model, &evidence).is_err(),
                "{publication} beside {sibling} was admitted"
            );
        }
    }
}

#[test]
fn a_template_beside_its_single_register_keeps_its_index_place() {
    let directory = edited(&[
        (
            "types/radio.toml",
            "[[registers]]\nname = \"RAD_MIXED\"",
            "[[registers]]\nname = \"RAD_SLOT\"\noffset = 0x30\n\n[[registers.fields]]\nname = \"VALUE\"\nbits = \"0\"\nclass = \"plain\"\n\n[[registers]]\nname = \"RAD_MIXED\"",
        ),
        (
            "policy.toml",
            "\"RAD_SLOT%s\", \"RAD_MIXED\"",
            "\"RAD_SLOT%s\", \"RAD_SLOT\", \"RAD_MIXED\"",
        ),
        (
            "policy.toml",
            "\"RAD_PORT\", \"RAD_SLOT%s\", \"RAD_MIXED\"",
            "\"RAD_PORT\", \"RAD_SLOT%s\", \"RAD_SLOT\", \"RAD_MIXED\"",
        ),
    ]);
    let (model, policy) = load(&directory);
    let rust = render(&model, &policy).expect("the edited fixture renders");
    assert!(
        rust.contains("pub fn read_slot(&self) -> slot::R"),
        "{rust}"
    );
    assert!(
        rust.contains(
            "pub fn read_slot_n(&self, index: oer_portable_values_bounded::Index<4>) -> slot_n::R"
        ),
        "{rust}"
    );
}

#[test]
fn a_part_reaching_a_narrow_word_is_refused() {
    let error = rejection(&[
        (
            "policy.toml",
            "\"RAD_STATE\", \"RAD_CH%s.CONF\"",
            "\"RAD_STATE\", \"RAD_HALF%s\", \"RAD_CH%s.CONF\"",
        ),
        (
            "policy.toml",
            "registers = [\"RAD_HALF%s\", \"RAD_CH0.CNT\"]",
            "registers = [\"RAD_CH0.CNT\"]",
        ),
    ]);
    assert_eq!(error.entity, "RadioPeripherals.Task");
    assert!(error.reason.contains("16-bit word"), "{error}");
}

/// A part that owns an array of byte registers reaches each by its own byte
/// access, lists them apart from its words, and the claims' check counts
/// the word that holds them.
#[test]
fn a_part_owning_byte_registers_reaches_them_by_bytes() {
    let output = rendered_with(&[
        (
            "types/radio.toml",
            "width = 16\ndim = { count = 2, stride = 2 }",
            "width = 8\ndim = { count = 2, stride = 1 }",
        ),
        (
            "types/radio.toml",
            "name = \"V\"\nbits = \"15:0\"",
            "name = \"V\"\nbits = \"7:0\"",
        ),
        (
            "policy.toml",
            "\"RAD_STATE\", \"RAD_CH%s.CONF\"",
            "\"RAD_STATE\", \"RAD_HALF%s\", \"RAD_CH%s.CONF\"",
        ),
        (
            "policy.toml",
            "registers = [\"RAD_HALF%s\", \"RAD_CH0.CNT\"]",
            "registers = [\"RAD_CH0.CNT\"]",
        ),
    ]);
    assert!(
        output.contains("read_byte_indexed::<0x70, 0x1, 2>(index)"),
        "{output}"
    );
    assert!(output.contains("write_byte_indexed::<0x70, 0x1, 2>(index,"));
    assert!(output.contains("const OWNED_BYTES: &'static [usize] = &[0x70, 0x71];"));
    assert!(output.contains("const BYTES: &'static [usize] = &[0x70, 0x71];"));
    assert!(
        output
            .contains("<super::radio::TaskWords as oer_portable_machine_mmio::Registers>::BYTES)")
            || output.contains(
                "<super::radio::Radio0Division as oer_portable_machine_mmio::Registers>::BYTES)"
            ),
        "the claims' check lists the block's bytes: {output}"
    );
}

#[test]
fn a_division_of_more_than_four_parts_is_refused() {
    // Four watchers, each holding a word of its own and observing the
    // configuration, join the task and the handler in one division.
    let parts = ["RAD_CH0.CNT", "RAD_CH1.CNT", "RAD_SLOT0", "RAD_SLOT1"]
        .iter()
        .enumerate()
        .map(|(index, word)| {
            format!(
                "[[partitions.parts]]\nname = \"Watcher{index}\"\ninstance = \"RADIO0\"\nregisters = [\"{word}\"]\nobserves = [\"RAD_CONFIG\"]\ndescription = \"A watcher.\"\nsources = [\"SRC_DRIVER\"]\n\n"
            )
        })
        .collect::<String>();
    let error = rejection(&[
        (
            "policy.toml",
            "[[partitions]]\nname = \"SecondPeripherals\"",
            &format!("{parts}[[partitions]]\nname = \"SecondPeripherals\""),
        ),
        (
            "policy.toml",
            "\"RAD_SLOT%s\", \"RAD_MIXED\"",
            "\"RAD_SLOT2\", \"RAD_SLOT3\", \"RAD_MIXED\"",
        ),
        (
            "policy.toml",
            "\"RAD_CH%s.CONF\", \"RAD_CH1.CNT\"]",
            "\"RAD_CH%s.CONF\"]",
        ),
        (
            "policy.toml",
            "registers = [\"RAD_HALF%s\", \"RAD_CH0.CNT\"]",
            "registers = [\"RAD_HALF%s\"]",
        ),
    ]);
    assert_eq!(error.entity, "RADIO0");
    assert!(error.reason.contains("at most four"), "{error}");
}

#[test]
fn a_word_with_an_unknown_lane_has_no_writer_from_zero() {
    let rust = rendered_with(&[(
        "types/radio.toml",
        "name = \"ARGUMENT\"\nbits = \"15:8\"\nclass = \"write-only\"",
        "name = \"ARGUMENT\"\nbits = \"15:8\"\nclass = \"write-only\"\n\n[[registers.fields]]\nname = \"UNRESOLVED\"\nbits = \"23:16\"\nclass = \"unknown\"",
    )]);
    assert!(!rust.contains("pub fn write_command("), "{rust}");
}

#[test]
fn a_command_start_refuses_a_lane_it_can_neither_keep_nor_zero() {
    let error = rejection(&[(
        "types/radio.toml",
        "[[registers.fields]]\nname = \"CFG\"\nbits = \"7:4\"\nclass = \"plain\"",
        "[[registers.fields]]\nname = \"CFG\"\nbits = \"7:4\"\nclass = \"plain\"\n\n[[registers.fields]]\nname = \"SEEN\"\nbits = \"8\"\nclass = \"hardware-written\"",
    )]);
    assert_eq!(error.entity, "RAD_CMD.SEEN");
    assert!(error.reason.contains("neither keep nor zero"), "{error}");
}

#[test]
fn generated_names_never_collide() {
    // A field's getter against another's `_variant` getter.
    let error = rejection(&[(
        "types/radio.toml",
        "name = \"VERSION\"\nbits = \"31:24\"",
        "name = \"MODE_VARIANT\"\nbits = \"31:24\"",
    )]);
    assert_eq!(error.entity, "RADIO.RAD_CONFIG.MODE_VARIANT");
    assert!(error.reason.contains("mode_variant"), "{error}");
    // Two types whose modules normalize alike.
    let error = rejection(&[
        ("types/etm.toml", "name = \"ETM\"", "name = \"RADIO_\""),
        ("chip.toml", "type = \"ETM\"", "type = \"RADIO_\""),
    ]);
    assert!(error.reason.contains("module `radio`"), "{error}");
}

#[test]
fn a_snapshot_clear_word_has_no_trigger_writer() {
    let rust = rendered();
    // `RAD_EVENT_CLR` holds three triggers but only its acknowledgement
    // writes it.
    assert!(!rust.contains("pub fn trigger_event_clr("), "{rust}");
}

#[test]
fn a_link_into_an_unheld_word_has_no_control() {
    let rendered = rendered_with(&[
        (
            "types/counter.toml",
            "name = \"STEP\"\nbits = \"3:0\"\nclass = \"plain\"\n",
            "name = \"STEP\"\nbits = \"3:0\"\nclass = \"plain\"\n\n\
             [[registers.fields]]\nname = \"RADIO_CLK_EN\"\nbits = \"4\"\nclass = \"plain\"\n",
        ),
        (
            "chip.toml",
            "name = \"RADIO0\"\ntype = \"RADIO\"\nbase = 0x60000000\nextent = { size = 0x1000 }\nsources = [\"SRC_HEADER\"]\n",
            "name = \"RADIO0\"\ntype = \"RADIO\"\nbase = 0x60000000\nextent = { size = 0x1000 }\nsources = [\"SRC_HEADER\"]\n\
             clocks = [\n  { role = \"bus\", field = \"COUNTER.MODE.RADIO_CLK_EN\", sources = [\"SRC_HEADER\"] },\n]\n",
        ),
        (
            "policy.toml",
            "[[partitions.parts]]\nname = \"Mode\"\ninstance = \"COUNTER\"\nregisters = [\"MODE\"]\n\n",
            "",
        ),
        (
            "policy.toml",
            "[[unclaimed]]\ninstance = \"RADIO0\"",
            "[[unclaimed]]\ninstance = \"COUNTER\"\nregisters = [\"MODE\"]\nreason = \"No driver reaches it.\"\n\n[[unclaimed]]\ninstance = \"RADIO0\"",
        ),
    ]);
    assert!(!rendered.contains("fn set_radio0_bus_clock"));
}

/// The fixture with `RADIO_CLK_EN` in the held `MODE` word, linked as
/// `RADIO0`'s bus clock, and `field` the field's other lines.
fn linked_clock(field: &str) -> [(&'static str, String, String); 2] {
    [
        (
            "types/counter.toml",
            "name = \"STEP\"\nbits = \"3:0\"\nclass = \"plain\"\n".to_owned(),
            format!(
                "name = \"STEP\"\nbits = \"3:0\"\nclass = \"plain\"\n\n\
                 [[registers.fields]]\nname = \"RADIO_CLK_EN\"\nbits = \"4\"\nclass = \"plain\"\n{field}"
            ),
        ),
        (
            "chip.toml",
            "name = \"RADIO0\"\ntype = \"RADIO\"\nbase = 0x60000000\nextent = { size = 0x1000 }\nsources = [\"SRC_HEADER\"]\n".to_owned(),
            "name = \"RADIO0\"\ntype = \"RADIO\"\nbase = 0x60000000\nextent = { size = 0x1000 }\nsources = [\"SRC_HEADER\"]\n\
             clocks = [\n  { role = \"bus\", field = \"COUNTER.MODE.RADIO_CLK_EN\", sources = [\"SRC_HEADER\"] },\n]\n"
                .to_owned(),
        ),
    ]
}

fn edits<'a>(owned: &'a [(&'static str, String, String)]) -> Vec<(&'static str, &'a str, &'a str)> {
    owned
        .iter()
        .map(|(path, from, to)| (*path, from.as_str(), to.as_str()))
        .collect()
}

#[test]
fn a_linked_one_bit_field_without_named_values_is_refused() {
    let error = rejection(&edits(&linked_clock("")));
    assert!(error.reason.contains("carries named values"), "{error}");
}

#[test]
fn a_linked_field_s_control_takes_its_named_values() {
    let rendered = rendered_with(&edits(&linked_clock(
        "values = [{ name = \"CLOSED\", value = 0x0, sources = [\"SRC_HEADER\"] }, \
         { name = \"OPEN\", value = 0x1, sources = [\"SRC_HEADER\"] }]\n",
    )));
    assert!(
        rendered.contains("pub fn set_radio0_bus_clock(&mut self, gate: mode::RadioClkEn)"),
        "{rendered}"
    );
    // The field has its values' setter and getter, not the bit's forms.
    assert!(rendered.contains("pub fn set_radio_clk_en(&mut self, value: RadioClkEn)"));
    assert!(!rendered.contains("pub fn clear_radio_clk_en("));
    assert!(!rendered.contains("pub fn assign_radio_clk_en("));
}

const GATE: &str = "values = [{ name = \"CLOSED\", value = 0x0, sources = [\"SRC_HEADER\"] }, \
                    { name = \"OPEN\", value = 0x1, sources = [\"SRC_HEADER\"] }]\n";

/// The part `Mode`, whose word holds `RADIO0`'s bus clock, lent.
fn lent(edits: &mut Vec<(&'static str, String, String)>) {
    let part = "name = \"Mode\"\ninstance = \"COUNTER\"\nregisters = [\"MODE\"]\n";
    edits.push((
        "policy.toml",
        part.to_owned(),
        format!("{part}lent = true\ndescription = \"Lent.\"\nsources = [\"SRC_DRIVER\"]\n"),
    ));
}

#[test]
fn a_lent_part_gives_each_instance_a_view_of_its_own_operations() {
    // `ETM`'s reset beside the clock of `RADIO0`, in one word.
    let mut owned = linked_clock(&format!(
        "{GATE}\n[[registers.fields]]\nname = \"ETM_RST_EN\"\nbits = \"5\"\nclass = \"plain\"\n{GATE}"
    ))
    .to_vec();
    lent(&mut owned);
    owned.push((
        "chip.toml",
        "name = \"ETM\"\ntype = \"ETM\"\n".to_owned(),
        "name = \"ETM\"\ntype = \"ETM\"\nresets = [\n  { role = \"block\", field = \"COUNTER.MODE.ETM_RST_EN\", sources = [\"SRC_HEADER\"] },\n]\n".to_owned(),
    ));
    let rust = rendered_with(&edits(&owned));
    let between = |from: &str, to: &str| {
        let rest = rust
            .split_once(from)
            .unwrap_or_else(|| panic!("{from}: {rust}"))
            .1;
        rest.split_once(to).expect("the end").0.to_owned()
    };
    let radio = between("> ModeRadio0<'_, P> {", "\n}\n\n");
    assert!(
        radio.contains("pub fn set_bus_clock(&self, gate: mode::RadioClkEn)")
            && radio.contains("0x00000010>"),
        "{radio}"
    );
    assert!(!radio.contains("reset"), "{radio}");
    let etm = between("> ModeEtm<'_, P> {", "\n}\n\n");
    assert!(
        etm.contains("pub fn set_block_reset(&self, reset: mode::EtmRstEn)")
            && !etm.contains("clock"),
        "{etm}"
    );
    // The part has no operation of an instance, and gives the views by its
    // own exclusive borrow.
    assert!(!rust.contains("fn set_radio0_bus_clock") && !rust.contains("fn set_etm_block_reset"));
    assert!(
        rust.contains("pub fn lend(&mut self) -> ModeViews<'_, P>"),
        "{rust}"
    );
    let words = between("Registers for ModeWords {", "}");
    assert!(words.contains("sharing::Lent"), "{words}");
}

#[test]
fn a_part_lent_to_one_instance_is_refused() {
    let mut owned = linked_clock(GATE).to_vec();
    lent(&mut owned);
    let error = rejection(&edits(&owned));
    assert!(error.reason.contains("several instances"), "{error}");
}

#[test]
fn a_mixed_trigger_requires_safe_replay_of_every_other_lane() {
    for lane in [
        "class = \"write-one-to-clear\"\nwrite-values-only = true\nvalues = [{ name = \"ACK\", value = 1 }]",
        "class = \"hardware-written\"",
        "class = \"unknown\"",
        "class = \"self-clearing\"",
    ] {
        let replacement = format!(
            "name = \"EVENT\"\nbits = \"8\"\n{lane}\n\n[[registers.fields]]\nname = \"PENDING\"\nbits = \"9\"\nclass = \"write-one-to-clear\"\n\n[[registers.fields]]\nname = \"START\"\nbits = \"16\"\nclass = \"write-trigger\""
        );
        let rust = rendered_with(&[(
            "types/radio.toml",
            "name = \"KEY\"\nbits = \"15:8\"\nclass = \"write-only\"",
            &replacement,
        )]);
        assert!(!rust.contains("pub fn trigger_mixed_start("), "{lane}");
    }
}

#[test]
fn instance_families_follow_one_and_three_harts() {
    for harts in [1, 3] {
        let directory = edited(&[
            (
                "chip.toml",
                "name = \"COUNTER\"",
                "name = \"COUNTER%s\"\ndim = { count = \"harts\", stride = 0x1000 }",
            ),
            ("platform.toml", "", &synthetic::platform(harts)),
        ]);
        let evidence = RegisterEvidenceSet::load_all(&directory, &[at("evidence.toml")]).unwrap();
        let facts = synthetic::facts_at(&directory, &at("platform.toml")).unwrap();
        let model = ChipModel::load(
            &directory,
            Path::new(synthetic::DIR),
            &at("chip.toml"),
            &evidence,
            &facts,
        )
        .unwrap();
        assert_eq!(
            model
                .instances()
                .iter()
                .filter(|i| i.block_type == "COUNTER")
                .count(),
            harts as usize
        );
    }
}

#[test]
fn a_count_of_the_facts_needs_the_facts() {
    let error = model_rejection(&[(
        "chip.toml",
        "name = \"COUNTER\"",
        "name = \"COUNTER%s\"\ndim = { count = \"harts\", stride = 0x1000 }",
    )]);
    assert!(error.contains("needs the chip's facts"), "{error}");
}

#[test]
fn a_geometry_without_harts_or_with_its_boot_hart_outside_is_refused() {
    assert!(crate::chip_model::Geometry::new(0, 0, 48, 3).is_err());
    assert!(crate::chip_model::Geometry::new(2, 2, 48, 3).is_err());
    assert!(crate::chip_model::Geometry::new(2, 1, 48, 3).is_ok());
}

#[test]
fn an_instance_without_hart_local_keeps_one_claim_and_one_check() {
    let rust = rendered();
    assert!(!rust.contains("super::HARTS]"), "{rust}");
    assert_eq!(
        rust.matches("oer_portable_machine_mmio::check::disjoint_blocks(")
            .count(),
        1
    );
    // With hart facts but no hart-local instance, the ownership is the same.
    let with_facts = hart_local(2, &[]).expect("the fixture with hart facts renders");
    let ownership = |text: &str| {
        text.split("pub mod ownership {")
            .nth(1)
            .expect("the ownership module")
            .to_owned()
    };
    assert_eq!(ownership(&rust), ownership(&with_facts));
}

#[test]
fn a_shared_part_on_a_hart_local_instance_is_refused() {
    let error = hart_local(2, &["COUNTER"]).expect_err("a shared hart-local part is refused");
    assert!(error.contains("hart-local"), "{error}");
}

#[test]
fn a_hart_s_proof_belongs_to_a_shared_part_on_a_hart_local_instance() {
    // On an instance every hart reaches as one.
    let error = rejection(&[(
        "policy.toml",
        "registers = [\"COUNT\", \"UPDATE\", \"LATCH\"]\nshared = true",
        "registers = [\"COUNT\", \"UPDATE\", \"LATCH\"]\nshared = true\nhart-proof = \"oer_portable_machine_riscv::OnHart\"",
    )]);
    assert!(error.reason.contains("hart-local"), "{error}");
    // On a part that is not shared.
    let error = pending_bytes(&[(
        "policy.toml",
        "name = \"Mode\"\ninstance = \"COUNTER\"\nregisters = [\"MODE\"]",
        "name = \"Mode\"\ninstance = \"COUNTER\"\nregisters = [\"MODE\"]\nhart-proof = \"oer_portable_machine_riscv::OnHart\"\ndescription = \"Mode.\"\nsources = [\"SRC_DRIVER\"]",
    )]);
    let error = error.expect_err("a hart's proof on a part that is not shared is refused");
    assert!(
        error.contains("only a shared part takes a hart's proof"),
        "{error}"
    );
}

#[test]
fn a_shared_part_with_a_hart_s_proof_stores_only_whole_byte_images() {
    // An image that keeps the other bits is no stored image.
    let error = pending_bytes(&[(
        "policy.toml",
        "value = 0x01\nwhole-word = true",
        "value = 0x01",
    )])
    .expect_err("a partial image is refused");
    assert!(error.contains("whole-word"), "{error}");
}

#[test]
fn only_a_shared_part_s_byte_registers_are_observed_apart() {
    // The counter's mode part reading the shared counter's 32-bit word.
    let error = rejection(&[(
        "policy.toml",
        "name = \"Mode\"\ninstance = \"COUNTER\"\nregisters = [\"MODE\"]",
        "name = \"Mode\"\ninstance = \"COUNTER\"\nregisters = [\"MODE\"]\nobserves = [\"COUNT\"]\ndescription = \"Mode.\"\nsources = [\"SRC_DRIVER\"]",
    )]);
    assert!(
        error
            .reason
            .contains("only a shared part's byte registers are observed apart"),
        "{error}"
    );
}

#[test]
fn a_named_value_outside_the_write_range_has_no_conversion() {
    let rust = rendered_with(&[(
        "types/radio.toml",
        "write-range = { min = 1, max = 5 }",
        "write-range = { min = 1, max = 5 }\n\
         values = [{ name = \"OFF\", value = 0 }, { name = \"HIGH\", value = 5 }]",
    )]);
    assert!(rust.contains("pub enum Level {"), "{rust}");
    assert!(!rust.contains("impl From<Level> for"), "{rust}");
}

#[test]
fn an_eight_or_sixteen_bit_field_is_cut_from_its_own_start_into_its_width() {
    let rust = rendered_with(&[(
        "types/counter.toml",
        "name = \"STEP\"\nbits = \"3:0\"\nclass = \"plain\"",
        "name = \"STEP\"\nbits = \"15:8\"\nclass = \"plain\"\n\n\
         [[registers.fields]]\nname = \"SPAN\"\nbits = \"31:16\"\nclass = \"plain\"",
    )]);
    // Each field is cut at its own start, by its width, into the number of
    // its width: no mask, shift or cast is written.
    assert!(
        rust.contains(
            "pub const fn step(self) -> u8 {\noer_portable_values_bounded::bits::U8::<8>::field_u32::<8>(self.0).get()"
        ),
        "{rust}"
    );
    assert!(
        rust.contains(
            "pub const fn span(self) -> u16 {\noer_portable_values_bounded::bits::U16::<16>::field_u32::<16>(self.0).get()"
        ),
        "{rust}"
    );
    for written in ["self.0 >>", ") as u8", ") as u16", "self.0 as u"] {
        assert!(!rust.contains(written), "{written}\n{rust}");
    }
}

#[test]
fn a_complete_dictionary_has_no_conversion_into_a_number() {
    let rust = rendered_with(&[(
        "types/radio.toml",
        "schema = 3\n",
        "schema = 3\n\n[[dictionaries]]\nname = \"LANE\"\n\
         description = \"A lane that is shut or open.\"\nwidth = 1\n\
         values = [{ name = \"SHUT\", value = 0, sources = [\"SRC_HEADER\"] }, \
         { name = \"OPEN\", value = 1, sources = [\"SRC_HEADER\"] }]\n\
         sources = [\"SRC_HEADER\"]\n",
    )]);
    assert!(rust.contains("pub enum Lane {"), "{rust}");
    assert!(!rust.contains("impl From<Lane> for"), "{rust}");
}

/// The model's load error of the fixture with `edits`.
fn model_rejection(edits: &[(&str, &str, &str)]) -> String {
    let directory = edited(edits);
    let evidence = RegisterEvidenceSet::load_all(&directory, &[at("evidence.toml")])
        .expect("the fixture evidence loads");
    let facts = synthetic::facts_at(&directory, &at("platform.toml")).expect("the fixture facts");
    match ChipModel::load(
        &directory,
        Path::new(synthetic::DIR),
        &at("chip.toml"),
        &evidence,
        &facts,
    ) {
        Ok(_) => panic!("the edited fixture loads"),
        Err(error) => error.to_string(),
    }
}

const LATCH_VALUE: &str = "name = \"VALUE\"\nbits = \"31:0\"\nclass = \"plain\"";
const COUNT_COUNT: &str = "name = \"COUNT\"\nbits = \"31:0\"\nclass = \"read-only\"";

#[test]
fn a_carried_layout_gets_a_typed_setter_and_getter_beside_the_field_s_own() {
    let rendered = rendered_with(&[
        (
            "types/counter.toml",
            LATCH_VALUE,
            "name = \"VALUE\"\nbits = \"31:0\"\nclass = \"plain\"\ncarries = [\"RX_DESCRIPTOR.CONTROL\"]",
        ),
        (
            "types/counter.toml",
            COUNT_COUNT,
            "name = \"COUNT\"\nbits = \"31:0\"\nclass = \"read-only\"\ncarries = [\"RX_DESCRIPTOR.CONTROL\"]",
        ),
    ]);
    assert!(rendered.contains(
        "pub fn set_value_control(&mut self, value: super::super::layouts::RxDescriptorControl) -> &mut Self"
    ));
    assert!(rendered.contains(
        "pub const fn value_control(self) -> super::super::layouts::RxDescriptorControl"
    ));
    // A read-only field reads as the layout and has no setter.
    assert!(rendered.contains(
        "pub const fn count_control(self) -> super::super::layouts::RxDescriptorControl"
    ));
    assert!(!rendered.contains("pub fn set_count_control("));
    // The field's own accessors stay.
    assert!(rendered.contains("pub fn set_value(&mut self, value: u32) -> &mut Self"));
    // Layout ranges start from their generated zero.
    assert!(rendered.contains("pub const ZERO: Self = Self(0);"));
}

#[test]
fn a_carried_layout_wider_than_its_field_or_unknown_is_refused() {
    let wide = model_rejection(&[(
        "types/radio.toml",
        "name = \"LOW\"\nbits = \"23:0\"\nclass = \"plain\"",
        "name = \"LOW\"\nbits = \"23:0\"\nclass = \"plain\"\ncarries = [\"RX_DESCRIPTOR.CONTROL\"]",
    )]);
    assert!(
        wide.contains("reaches bit 31, past the field's 24 bits"),
        "{wide}"
    );
    let unknown = model_rejection(&[(
        "types/counter.toml",
        LATCH_VALUE,
        "name = \"VALUE\"\nbits = \"31:0\"\nclass = \"plain\"\ncarries = [\"RX_DESCRIPTOR.STATUS\"]",
    )]);
    assert!(unknown.contains("names no layout range"), "{unknown}");
    let twice = model_rejection(&[(
        "types/counter.toml",
        LATCH_VALUE,
        "name = \"VALUE\"\nbits = \"31:0\"\nclass = \"plain\"\ncarries = [\"RX_DESCRIPTOR.CONTROL\", \"RX_DESCRIPTOR.CONTROL\"]",
    )]);
    assert!(twice.contains("carried twice"), "{twice}");
    let trigger = model_rejection(&[(
        "types/counter.toml",
        "name = \"UPDATE\"\nbits = \"0\"\nclass = \"write-trigger\"",
        "name = \"UPDATE\"\nbits = \"0\"\nclass = \"write-trigger\"\ncarries = [\"RX_DESCRIPTOR.CONTROL\"]",
    )]);
    assert!(
        trigger.contains("only a plain, write-only or read-only field"),
        "{trigger}"
    );
}

#[test]
fn a_carried_word_is_cut_to_its_field_and_read_back_to_its_range_s_bits() {
    let rendered = rendered_with(&[
        (
            "layouts/rx-descriptor.toml",
            "name = \"OWNER\"\nbits = \"31\"",
            "name = \"OWNER\"\nbits = \"3\"",
        ),
        (
            "types/counter.toml",
            "name = \"STEP\"\nbits = \"3:0\"\nclass = \"plain\"",
            "name = \"STEP\"\nbits = \"7:4\"\nclass = \"plain\"\ncarries = [\"RX_DESCRIPTOR.CONTROL\"]",
        ),
    ]);
    // The setter writes the word's four low bits alone into bits 7:4; the
    // range's word is the register's width, so it is not widened.
    assert!(
        rendered.contains(
            "self.0 = oer_portable_values_bounded::bits::U32::<4>::field::<0>(value.0).place::<4>(self.0);"
        ),
        "{rendered}"
    );
    // The getter hands the range only the bit its field reaches: the field
    // cut up to that bit, the three bits below it cleared.
    assert!(rendered.contains(
        "super::super::layouts::RxDescriptorControl(oer_portable_values_bounded::bits::U32::<3>::ZERO.place::<0>(oer_portable_values_bounded::bits::U32::<4>::field::<4>(self.0).get()))"
    ));
}

#[test]
fn a_pointer_to_a_member_writes_the_member_s_address() {
    let rust = rendered_with(&[(
        "types/radio.toml",
        "encoding = { width = 32, shift = 0 }, sources = [\"SRC_DRIVER\"] }",
        "encoding = { width = 32, shift = 0 }, sources = [\"SRC_DRIVER\"], member-offset = 4 }",
    )]);
    // The layout's address with the member's offset added is the whole
    // word the field holds; the bare layout address is never written.
    assert!(
        rust.contains("value.address().get().wrapping_add(0x4)"),
        "{rust}"
    );
    assert!(
        !rust.contains("self.0.read::<0x5c>() | value.address().get());"),
        "{rust}"
    );
}

#[test]
fn the_source_words_hold_a_bit_per_interrupt_source() {
    assert!(rendered().contains("pub const INTERRUPT_SOURCE_WORDS: usize = 1;"));
    for (count, words) in [(1, 1), (32, 1), (33, 2), (169, 6)] {
        assert_eq!(super::source_words(count), words, "{count}");
    }
}

#[test]
fn a_field_s_start_is_rendered_beside_its_width() {
    let rendered = rendered();
    // RAD_CONFIG.MODE holds bits 9:8; LEVEL bits 6:4.
    for (width, start, mask) in [
        (
            "pub const MODE_WIDTH: u32 = 2;",
            "pub const MODE_START: u32 = 8;",
            "pub const MODE_MASK: u32 = 0x300;",
        ),
        (
            "pub const LEVEL_WIDTH: u32 = 3;",
            "pub const LEVEL_START: u32 = 4;",
            "pub const LEVEL_MASK: u32 = 0x70;",
        ),
    ] {
        let at = rendered
            .find(width)
            .unwrap_or_else(|| panic!("{width}\n{rendered}"));
        let rest = rendered.get(at..).unwrap_or_default();
        let start_at = rest.find(start).unwrap_or_else(|| panic!("{start}"));
        let mask_at = rest.find(mask).unwrap_or_else(|| panic!("{mask}"));
        assert!(
            start_at < mask_at,
            "the start lies between the width and the mask"
        );
    }
}

/// A die behind a command port, its directory `die/`: its mode register
/// by index and one command, the shape's.
const DIE: &str = r#"
[type]
name = "DIE"
description = "Synthetic die behind a command port."
space = "byte-registers"
sources = ["SRC_DIE"]

[review]
sources = ["SRC_DIE"]
provenance = "imported"
accuracy = "exact"
completeness = "complete"
naming = "vendor"

[[registers]]
name = "MR2"
offset = 0x2
width = 8

[[commands]]
name = "MODE_REGISTER_READ"
description = "Read a pair."
mode = "8D-8D-8D"
opcode = { bits = 16, value = 0x4040 }
address-bits = 32
dummy = "caller"
data = { direction = "in", bits = 16 }
sources = ["SRC_DIE"]
"#;

const DIE_SOURCES: &str = r#"
[[sources]]
id = "SRC_DIE"
description = "The die's header."
"#;

/// The synthetic chip with the die at `die/` behind `port`'s command port,
/// its part naming `device` as its PSRAM die's directory.
fn behind_a_command_port(port: &str, device: &str) -> Vec<(&'static str, String, String)> {
    attached_to(port, "COUNTER", device)
}

/// The fixture with a command port on the MMIO instance `port` and one
/// device the facts attach to `attached`, its unit `device`.
fn attached_to(port: &str, attached: &str, device: &str) -> Vec<(&'static str, String, String)> {
    let mut edits = vec![
        ("die/facts/type.toml", String::new(), DIE.to_owned()),
        (
            "die/facts/sources.toml",
            String::new(),
            DIE_SOURCES.to_owned(),
        ),
        (
            "chip.toml",
            "[[layout-placements]]".to_owned(),
            format!(
                "[[command-port.instances]]\nname = \"PSRAM\"\nport = \"{port}\"\nsources = [\"SRC_HEADER\"]\n\n[[layout-placements]]"
            ),
        ),
    ];
    edits.push((
        "platform.toml",
        "kind = \"dma\"\n".to_owned(),
        format!("kind = \"dma\"\n\n[[devices]]\nport = \"{attached}\"\nunit = \"{device}\"\n"),
    ));
    edits
}

#[test]
fn a_device_behind_a_command_port_is_checked_and_renders_nothing_in_the_pac() {
    let (model, _) = synthetic::load(
        &synthetic::edited(&behind_a_command_port("COUNTER", "/fixture/die")).expect("the fixture"),
    )
    .expect("the device loads");
    let [port] = model.command_ports() else {
        panic!("one command port");
    };
    assert_eq!(
        (port.port.as_str(), port.device_types.as_slice()),
        ("COUNTER", ["DIE".to_owned()].as_slice())
    );
    let output =
        try_render(&behind_a_command_port("COUNTER", "/fixture/die")).expect("the chip renders");
    // The device's crate renders its type: the PAC holds none of it.
    assert!(!output.contains("command_port"), "{output}");
    assert!(!output.contains("pub mod die {"), "{output}");
    assert!(!output.contains("ModeRegisterRead"), "{output}");
}

#[test]
fn a_device_names_its_unit() {
    let mut edits = behind_a_command_port("COUNTER", "/fixture/die");
    let (_, _, platform) = edits.last_mut().expect("the device's edit");
    *platform = platform.replace("unit = \"/fixture/die\"\n", "");
    let error = synthetic::edited(&edits)
        .and_then(|fixture| synthetic::load(&fixture).map(|_| ()))
        .expect_err("a device without its unit");
    assert!(error.to_string().contains("unit"), "{error}");
}

#[test]
fn a_device_attached_to_no_command_port_is_refused() {
    let error = try_render(&attached_to("COUNTER", "ELSEWHERE", "/fixture/die"))
        .expect_err("no such command port");
    assert!(
        error.contains("attach a device to ELSEWHERE, which is no command port"),
        "{error}"
    );
}

#[test]
fn a_part_s_device_whose_type_does_not_load_is_refused() {
    let error = try_render(&behind_a_command_port("COUNTER", "/fixture/missing"))
        .expect_err("no such directory");
    assert!(error.contains("missing"), "{error}");
    let mut edits = behind_a_command_port("COUNTER", "/fixture/die");
    edits[0].2 = DIE.replacen("space = \"byte-registers\"", "space = \"mmio\"", 1);
    assert!(edits[0].2.contains("\"mmio\""), "the edit applies");
    let error = try_render(&edits).expect_err("not a byte-registers space");
    assert!(error.contains("mmio"), "{error}");
}

#[test]
fn a_command_port_names_an_mmio_instance_as_its_port() {
    let error = try_render(&behind_a_command_port("NOWHERE", "/fixture/die")).expect_err("no port");
    assert!(error.contains("NOWHERE"), "{error}");
}

#[test]
fn a_second_command_port_on_the_same_controller_is_refused() {
    let mut edits = behind_a_command_port("COUNTER", "/fixture/die");
    edits.push((
        "chip.toml",
        "[[layout-placements]]".to_owned(),
        "[[command-port.instances]]\nname = \"PSRAM2\"\nport = \"COUNTER\"\nsources = [\"SRC_HEADER\"]\n\n[[layout-placements]]".to_owned(),
    ));
    let error = try_render(&edits).expect_err("the controller twice");
    assert!(error.contains("PSRAM2"), "{error}");
    assert!(
        error.contains("command port COUNTER is declared twice"),
        "{error}"
    );
}
