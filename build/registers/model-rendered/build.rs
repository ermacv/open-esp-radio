//! Renders the synthetic chip of `oer-build-registers-model`
//! (`synthetic`) in every variant the tests compile and run, and the hart
//! geometry of one and three harts, into `OUT_DIR/<variant>.rs`, and a
//! synthetic unit with memory layouts of its own into `unit_layouts.rs`.
//! Nothing rendered is committed.
use std::path::{Path, PathBuf};

use oer_build_chip_render::hart_geometry;
use oer_build_registers_model::synthetic;
use oer_build_registers_shape::unit::Unit;
use oer_host_os_files::Memory;

/// An edit `(path, from, to)` of the synthetic chip.
type Edit = (&'static str, String, String);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    for (name, edits) in variants() {
        let rust = synthetic::render(&edits).map_err(|error| format!("{name}: {error}"))?;
        std::fs::write(out.join(format!("{name}.rs")), rust)?;
    }
    std::fs::write(out.join("unit_layouts.rs"), unit_with_layouts()?)?;
    for (harts, more) in [(1_u32, 2_u32), (3, 4)] {
        let rust = hart_geometry(harts, 0)?;
        let declared = format!("HARTS: usize = {harts}");
        if !rust.contains(&declared) {
            return Err(format!("the geometry of {harts} declares no `{declared}`").into());
        }
        // The geometry with a count its harts do not match.
        let mismatched = rust.replace(&declared, &format!("HARTS: usize = {more}"));
        std::fs::write(out.join(format!("harts_{harts}.rs")), rust)?;
        std::fs::write(out.join(format!("harts_{harts}_mismatched.rs")), mismatched)?;
    }
    Ok(())
}

/// A unit whose registers hold a word and a byte range of its own layouts, and
/// the address of a node of its own in the instance's memory: whole, and as its
/// low bits beside the high ones.
fn unit_with_layouts() -> Result<String, Box<dyn std::error::Error>> {
    let fs = Memory::new();
    let directory = Path::new("/ip/vendor/pulse");
    let sources = "[[sources]]\nid = \"SRC_HEADER\"\ndescription = \"A manual.\"\n";
    for (file, text) in [
        ("type.toml", UNIT_TYPE),
        ("unit.toml", UNIT_DIVISION),
        ("sources.toml", sources),
        ("layouts/pair.toml", PAIR),
        ("layouts/record.toml", RECORD),
        ("layouts/node.toml", NODE),
        ("layouts/ring.toml", RING),
    ] {
        fs.put(&directory.join("facts").join(file), text.as_bytes())?;
    }
    Ok(Unit::load(&fs, directory)?.render()?)
}

/// Every variant by its name: the synthetic chip with its edits.
fn variants() -> Vec<(&'static str, Vec<Edit>)> {
    vec![
        ("fixture", Vec::new()),
        (
            "fixed_hardware_updated",
            owned(&[
                (
                    "policy.toml",
                    "chip = \"testchip\"",
                    "chip = \"testchip\"\n\n[[fixed-register-images]]\nname = \"configure_hw\"\nregister = \"RADIO0.RAD_HW\"\nvalue = 5\nsources = [\"SRC_DRIVER\"]",
                ),
                (
                    "types/radio.toml",
                    "[[registers]]\nname = \"RAD_DESC\"",
                    "[[registers.fields]]\nname = \"DIVIDER_RESET\"\nbits = \"2\"\nclass = \"write-trigger\"\n\n[[registers]]\nname = \"RAD_DESC\"",
                ),
            ]),
        ),
        ("fixed_image_1", fixed_image(1)),
        ("fixed_image_2", fixed_image(2)),
        (
            "unsampled_discard",
            owned(&[(
                "policy.toml",
                "chip = \"testchip\"",
                "chip = \"testchip\"\n\n[[fixed-register-images]]\nname = \"discard_startup\"\nregister = \"RADIO0.RAD_STATUS\"\nvalue = 3\nconsumed-event = \"All pre-bind pending belongs to the discarded epoch.\"\nsources = [\"SRC_DRIVER\"]",
            )]),
        ),
        ("read_observed", read_observed("")),
        (
            "read_observed_mixed",
            read_observed(
                "\n\n[[registers.fields]]\nname = \"CFG\"\nbits = \"7:4\"\nclass = \"plain\"",
            ),
        ),
        ("two_sources", owned(TWO_SOURCES)),
        ("shapes", owned(SHAPES)),
        (
            "shapes_refusing",
            shapes_with(&[
                (
                    "types/radio.toml",
                    "name = \"RAD_DESC\"\noffset = 0x5c\n",
                    "name = \"RAD_DESC\"\noffset = 0x5c\ndata-port = { sources = [\"SRC_HEADER\"] }\n",
                ),
                (
                    "types/counter.toml",
                    "name = \"STEP\"\nbits = \"3:0\"\nclass = \"plain\"",
                    "name = \"STEP\"\nbits = \"0\"\nclass = \"plain\"\nvalues = [{ name = \"OFF\", value = 0 }, { name = \"ON\", value = 1 }]\nwrite-range = { min = 1, max = 1 }",
                ),
                (
                    "types/radio.toml",
                    "name = \"START\"\nbits = \"16\"\nclass = \"write-trigger\"",
                    "name = \"START\"\nbits = \"16\"\nclass = \"write-trigger\"\nwrite-range = { min = 0, max = 0 }",
                ),
            ]),
        ),
        (
            "hardware_written_port",
            owned(&[(
                "types/radio.toml",
                "name = \"VALUE\"\nbits = \"31:0\"\nclass = \"plain\"",
                "name = \"VALUE\"\nbits = \"31:0\"\nclass = \"hardware-written\"",
            )]),
        ),
        (
            "hardware_written_word",
            owned(&[
                (
                    "types/radio.toml",
                    "name = \"VALUE\"\nbits = \"31:0\"\nclass = \"plain\"",
                    "name = \"VALUE\"\nbits = \"31:0\"\nclass = \"hardware-written\"",
                ),
                (
                    "types/radio.toml",
                    "name = \"RAD_PORT\"\noffset = 0x20\ndata-port = { sources = [\"SRC_HEADER\"] }\n",
                    "name = \"RAD_PORT\"\noffset = 0x20\n",
                ),
            ]),
        ),
        (
            "snapshot_events",
            owned(&[
                (
                    "policy.toml",
                    "status = \"RADIO0.RAD_EVENTS\"\n",
                    "status = \"RADIO0.RAD_EVENTS\"\nevents = [\"RADIO0.RAD_EVENTS.RX\"]\n",
                ),
                (
                    "policy.toml",
                    "masks = \"RADIO0.RAD_ENABLE\"\n",
                    "consumed-event = \"The task read both events.\\nIt has finished using the associated data.\"\n",
                ),
            ]),
        ),
        (
            "trigger_word_and_pointer_or",
            shapes_with(&[
                (
                    "types/radio.toml",
                    "[[groups]]\nname = \"RAD_CH%s\"",
                    "[[registers]]\nname = \"RAD_KICK\"\noffset = 0x90\n\n[[registers.fields]]\nname = \"GO\"\nbits = \"0\"\nclass = \"write-trigger\"\n\n[[registers.fields]]\nname = \"LEVEL\"\nbits = \"6:4\"\nclass = \"write-trigger\"\n\n[[groups]]\nname = \"RAD_CH%s\"",
                ),
                (
                    "policy.toml",
                    "\"RAD_LOW\", \"RAD_HIGH\", \"RAD_RXCTL\"]",
                    "\"RAD_LOW\", \"RAD_HIGH\", \"RAD_RXCTL\", \"RAD_KICK\"]",
                ),
                (
                    "policy.toml",
                    "\"RAD_LOW\", \"RAD_HIGH\", \"RAD_RXCTL\"]",
                    "\"RAD_LOW\", \"RAD_HIGH\", \"RAD_RXCTL\", \"RAD_KICK\"]",
                ),
                (
                    "policy.toml",
                    "[[fixed-register-sequences]]",
                    "[[field-or-modifies]]\nname = \"or_descriptor\"\nfield = \"RADIO0.RAD_DESC.PTR\"\nsources = [\"SRC_DRIVER\"]\n\n[[fixed-register-sequences]]",
                ),
            ]),
        ),
        (
            "element_range",
            owned(&[(
                "policy.toml",
                "[[fixed-register-sequences]]\nname = \"initialize_vendor_words\"",
                "[[fixed-register-sequences]]\nname = \"store_slots\"\nsteps = [{ register = \"RADIO0.RAD_SLOT%s\", first = 1, count = 2, value = 0xdeadbeef }]\nsources = [\"SRC_VENDOR\"]\n\n[[fixed-register-sequences]]\nname = \"initialize_vendor_words\"",
            )]),
        ),
        (
            "element_range_share",
            owned(&[
                (
                    "policy.toml",
                    "\"RAD_PORT\", \"RAD_SLOT%s\", \"RAD_MIXED\", \"RAD_VAGUE\", \"RAD_HW\", \"RAD_DESC\", \"WORD_0060_OPAQUE\", \"RAD_PUBLISH\", \"RAD_STATE\", \"RAD_CH%s.CONF\", \"RAD_CH1.CNT\"]",
                    "\"RAD_PORT\", \"RAD_MIXED\", \"RAD_VAGUE\", \"RAD_HW\", \"RAD_DESC\", \"WORD_0060_OPAQUE\", \"RAD_PUBLISH\", \"RAD_STATE\", \"RAD_CH%s.CONF\", \"RAD_CH1.CNT\"]\nelements = [{ register = \"RAD_SLOT%s\", first = 0, count = 2 }]",
                ),
                (
                    "policy.toml",
                    "registers = [\"RAD_HALF%s\", \"RAD_CH0.CNT\"]",
                    "registers = [\"RAD_HALF%s\", \"RAD_CH0.CNT\"]\nelements = [{ register = \"RAD_SLOT%s\", first = 2, count = 2 }]",
                ),
                (
                    "policy.toml",
                    "[[fixed-register-sequences]]\nname = \"initialize_vendor_words\"",
                    "[[fixed-register-sequences]]\nname = \"store_slots\"\nsteps = [{ register = \"RADIO0.RAD_SLOT%s\", first = 0, count = 2, value = 0xdeadbeef }]\nsources = [\"SRC_VENDOR\"]\n\n[[fixed-register-sequences]]\nname = \"initialize_vendor_words\"",
                ),
            ]),
        ),
        (
            "linked",
            owned(&[
                (
                    "types/counter.toml",
                    "name = \"STEP\"\nbits = \"3:0\"\nclass = \"plain\"\n",
                    "name = \"STEP\"\nbits = \"3:0\"\nclass = \"plain\"\n\n\
             [[registers.fields]]\nname = \"RADIO_CLK_EN\"\nbits = \"4\"\nclass = \"plain\"\nvalues = [{ name = \"CLOSED\", value = 0x0, sources = [\"SRC_HEADER\"] }, { name = \"OPEN\", value = 0x1, sources = [\"SRC_HEADER\"] }]\n\n\
             [[registers.fields]]\nname = \"RADIO_RST\"\nbits = \"5\"\nclass = \"plain\"\nvalues = [{ name = \"RELEASED\", value = 0x0, sources = [\"SRC_HEADER\"] }, { name = \"ASSERTED\", value = 0x1, sources = [\"SRC_HEADER\"] }]\n\n\
             [[registers.fields]]\nname = \"COMMON_CLK_EN\"\nbits = \"6\"\nclass = \"plain\"\nvalues = [{ name = \"CLOSED\", value = 0x0, sources = [\"SRC_HEADER\"] }, { name = \"OPEN\", value = 0x1, sources = [\"SRC_HEADER\"] }]\n",
                ),
                (
                    "chip.toml",
                    "name = \"RADIO0\"\ntype = \"RADIO\"\nbase = 0x60000000\nextent = { size = 0x1000 }\nsources = [\"SRC_HEADER\"]\n",
                    "name = \"RADIO0\"\ntype = \"RADIO\"\nbase = 0x60000000\nextent = { size = 0x1000 }\nsources = [\"SRC_HEADER\"]\n\
             clocks = [\n  { role = \"bus\", field = \"COUNTER.MODE.RADIO_CLK_EN\", sources = [\"SRC_HEADER\"] },\n  \
             { role = \"common\", field = \"COUNTER.MODE.COMMON_CLK_EN\", sources = [\"SRC_HEADER\"] },\n]\n\
             resets = [\n  { role = \"block\", field = \"COUNTER.MODE.RADIO_RST\", sources = [\"SRC_HEADER\"] },\n]\n\
             muxes = [\n  { role = \"step\", field = \"COUNTER.MODE.STEP\", inputs = { 0 = \"XTAL\" }, sources = [\"SRC_HEADER\"] },\n]\n",
                ),
                (
                    "chip.toml",
                    "name = \"RADIO1\"\ntype = \"RADIO\"\nbase = 0x60001000\nextent = { size = 0x1000 }\nsources = [\"SRC_HEADER\"]\n",
                    "name = \"RADIO1\"\ntype = \"RADIO\"\nbase = 0x60001000\nextent = { size = 0x1000 }\nsources = [\"SRC_HEADER\"]\n\
             clocks = [\n  { role = \"common\", field = \"COUNTER.MODE.COMMON_CLK_EN\", sources = [\"SRC_HEADER\"] },\n]\n",
                ),
                (
                    "chip.toml",
                    "[[ram-regions]]",
                    "[[shared-controls]]\nname = \"RADIO_COMMON\"\nfield = \"COUNTER.MODE.COMMON_CLK_EN\"\n\
             instances = [\"RADIO0\", \"RADIO1\"]\nsources = [\"SRC_HEADER\"]\n\n\
             [[clock-sources]]\nname = \"XTAL\"\nfrequency-hz = 40000000\nsources = [\"SRC_HEADER\"]\n\n[[ram-regions]]",
                ),
            ]),
        ),
        (
            "equal_encoding",
            owned(&[(
                "types/radio.toml",
                "{ name = \"FAST\", value = 1 }",
                "{ name = \"FAST\", value = 1 }, { name = \"FAST_WRITE\", value = 1 }",
            )]),
        ),
        (
            "block_geometry",
            owned(&[(
                "types/radio.toml",
                "",
                "[[geometry]]\nname = \"LINE_BYTES\"\nvalue = 64\nsources = [\"SRC_HEADER\"]\n",
            )]),
        ),
        (
            "mixed_triggers",
            owned(&[(
                "types/radio.toml",
                "name = \"KEY\"\nbits = \"15:8\"\nclass = \"write-only\"",
                "name = \"EVENT\"\nbits = \"8\"\nclass = \"write-one-to-clear\"\n\n[[registers.fields]]\nname = \"START\"\nbits = \"16\"\nclass = \"write-trigger\"\n\n[[registers.fields]]\nname = \"OTHER\"\nbits = \"17\"\nclass = \"write-trigger\"",
            )]),
        ),
        (
            "layout_constant",
            // OWNER between two fields of its word, so that a constant
            // setter's keeping of the others is seen through their getters.
            owned(&[(
                "layouts/rx-descriptor.toml",
                "bits = \"31\"",
                "bits = \"30:28\"\nwriter = \"cpu\"\ndescription = \"Who holds the descriptor.\"\n\n\
                 [[layout.words.fields]]\nname = \"LENGTH\"\nbits = \"27:0\"\nwriter = \"cpu\"\n\
                 description = \"The bits below the owner.\"\n\n\
                 [[layout.words.fields]]\nname = \"TOP\"\nbits = \"31\"",
            )]),
        ),
        (
            "layout_codes",
            // Named codes in a word of the CPU's: of a field that every code
            // covers, of two open ones, a byte among them, and of a bit.
            owned(&[(
                "layouts/rx-descriptor.toml",
                "bits = \"31\"",
                "bits = \"30:28\"\nwriter = \"cpu\"\ndescription = \"Who holds the descriptor.\"\n\
                 values = [{ name = \"CPU\", value = 1 }, { name = \"DMA\", value = 6 }]\n\n\
                 [[layout.words.fields]]\nname = \"MODE\"\nbits = \"9:8\"\nwriter = \"cpu\"\n\
                 values = [{ name = \"IDLE\", value = 0 }, { name = \"LE_1M\", value = 1 }, \
                 { name = \"LE_2M\", value = 2 }, { name = \"CODED\", value = 3 }]\n\
                 description = \"Every code has a name.\"\n\n\
                 [[layout.words.fields]]\nname = \"KIND\"\nbits = \"7:0\"\nwriter = \"cpu\"\n\
                 values = [{ name = \"FRAME\", value = 0xa5 }]\ndescription = \"A whole byte.\"\n\n\
                 [[layout.words.fields]]\nname = \"LAST\"\nbits = \"16\"\nwriter = \"cpu\"\n\
                 values = [{ name = \"END\", value = 1 }]\ndescription = \"One of a bit's codes.\"\n\n\
                 [[layout.words.fields]]\nname = \"TOP\"\nbits = \"31\"",
            )]),
        ),
        ("symbolic_harts_1", symbolic_harts(1)),
        ("symbolic_harts_3", symbolic_harts(3)),
        ("hart_local_2", synthetic::hart_local(2, &["RADIO1", "ETM"])),
        ("hart_local_3", synthetic::hart_local(3, &["RADIO1", "ETM"])),
        (
            "indexed_fields",
            owned(&[(
                "types/radio.toml",
                "name = \"RAD_ENABLE\"\nbits = \"0\"",
                "name = \"RAD_HART%s_ENABLE\"\ndim = { count = 2, stride = 1 }\nbits = \"0\"",
            )]),
        ),
        (
            "indexed_values",
            owned(&[(
                "types/radio.toml",
                "name = \"RAD_ENABLE\"\nbits = \"0\"\nclass = \"plain\"",
                "name = \"RAD_HART%s_ENABLE\"\ndim = { count = 2, stride = 1 }\nbits = \"0\"\nclass = \"plain\"\n\
         values = [{ name = \"OFF\", value = 0 }, { name = \"ON\", value = 1 }]\n\n\
         [[registers.fields]]\nname = \"HART%s_STALL\"\ndim = { count = 2, stride = -3 }\nbits = \"15:13\"\nclass = \"plain\"\n\
         values = [{ name = \"STALL\", value = 6 }, { name = \"RUN\", value = 7 }]",
            )]),
        ),
        (
            "record_word",
            owned(&[(
                "policy.toml",
                "chip = \"testchip\"\n",
                "chip = \"testchip\"\n\n[[record-words]]\nregister = \"RADIO1.RAD_EVENTS\"\nreason = \"A test record keeps it.\"\nsources = [\"SRC_DRIVER\"]\n",
            )]),
        ),
        ("pending_bytes", synthetic::pending_bytes()),
        (
            "named_values",
            owned(&[(
                "types/radio.toml",
                "name = \"RAD_ENABLE\"\nbits = \"0\"\nclass = \"plain\"",
                "name = \"RAD_ENABLE\"\nbits = \"0\"\nclass = \"plain\"\n\
         values = [{ name = \"OFF\", value = 0 }, { name = \"ON\", value = 1 }]",
            )]),
        ),
        (
            "definitions",
            owned(&[
                ("dictionaries.toml", "", DEFINITIONS),
                ("chip.toml", "", "definitions = \"dictionaries.toml\"\n"),
                (
                    "types/radio.toml",
                    "name = \"RAD_ENABLE\"\nbits = \"0\"\nclass = \"plain\"",
                    "name = \"RAD_ENABLE\"\nbits = \"0\"\nclass = \"plain\"\nvalues = { dictionary = \"GATE\" }\n\n\
             [[registers.fields]]\nname = \"STATES\"\nbits = \"15:12\"\nclass = \"plain\"\nflags = \"STATE_MAP\"",
                ),
            ]),
        ),
        (
            "one_bit_store",
            owned(&[(
                "types/counter.toml",
                "name = \"VALUE\"\nbits = \"31:0\"\nclass = \"plain\"",
                "name = \"VALUE\"\nbits = \"3\"\nclass = \"plain\"",
            )]),
        ),
        (
            "byte_array",
            owned(&[
                ("layouts/pair.toml", "", PAIR),
                ("layouts/pairs.toml", "", PAIRS),
                (
                    "chip.toml",
                    "layouts = [\"layouts/rx-descriptor.toml\"]",
                    "layouts = [\"layouts/rx-descriptor.toml\", \"layouts/pair.toml\", \"layouts/pairs.toml\"]",
                ),
            ]),
        ),
        (
            "window_and_narrowings",
            owned(&[
                (
                    "types/radio.toml",
                    "name = \"RAD_ENABLE\"\nbits = \"0\"\nclass = \"plain\"",
                    "name = \"RAD_ENABLE\"\nbits = \"0\"\nclass = \"plain\"\n\n\
             [[registers.fields]]\nname = \"WINDOW\"\nbits = \"15:12\"\nclass = \"plain\"\n\
             window = { quantity = \"u64\", from = 10, sources = [\"SRC_HEADER\"] }\n\n\
             [[registers.fields]]\nname = \"TRIM\"\nbits = \"3:1\"\nclass = \"plain\"",
                ),
                (
                    "policy.toml",
                    "[[partitions]]\nname = \"SecondPeripherals\"",
                    "[[vendor-narrowings]]\nname = \"set_trim_of_byte\"\nfield = \"RADIO0.RAD_CONFIG.TRIM\"\n\
             value = \"u8\"\nfrom = 1\narithmetic = \"low-bits\"\n\
             description = \"The vendor stores bits 3:1 of its byte.\"\nsources = [\"SRC_DRIVER\"]\n\n\
             [[vendor-narrowings]]\nname = \"set_trim_saturated\"\nfield = \"RADIO0.RAD_CONFIG.TRIM\"\n\
             value = \"i8\"\narithmetic = \"symmetric-saturation\"\n\
             description = \"The vendor clamps its signed trim to the field.\"\nsources = [\"SRC_DRIVER\"]\n\n\
             [[partitions]]\nname = \"SecondPeripherals\"",
                ),
            ]),
        ),
        (
            "shared_dictionary",
            owned(&[
                (
                    "types/radio.toml",
                    "",
                    "[[dictionaries]]\nname = \"LANE\"\n\
             description = \"A lane that is shut or open.\"\nwidth = 1\n\
             values = [{ name = \"SHUT\", value = 0, sources = [\"SRC_HEADER\"] }, \
             { name = \"OPEN\", value = 1, sources = [\"SRC_HEADER\"] }]\n\
             sources = [\"SRC_HEADER\"]\n",
                ),
                (
                    "types/radio.toml",
                    "name = \"RX\"\nbits = \"0\"\nclass = \"plain\"",
                    "name = \"RX\"\nbits = \"0\"\nclass = \"plain\"\nvalues = { dictionary = \"LANE\" }",
                ),
                (
                    "types/radio.toml",
                    "name = \"TX\"\nbits = \"1\"\nclass = \"plain\"",
                    "name = \"TX\"\nbits = \"1\"\nclass = \"plain\"\nvalues = { dictionary = \"LANE\" }",
                ),
            ]),
        ),
        (
            "named_value_conversion",
            owned(&[
                (
                    "types/radio.toml",
                    "name = \"ARGUMENT\"\nbits = \"15:8\"\nclass = \"write-only\"",
                    "name = \"ARGUMENT\"\nbits = \"15:8\"\nclass = \"write-only\"\n\
             values = [{ name = \"FIRST\", value = 1 }, { name = \"LAST\", value = 0xff }]",
                ),
                (
                    "types/radio.toml",
                    "write-range = { min = 1, max = 5 }",
                    "write-range = { min = 1, max = 5 }\n\
             values = [{ name = \"LOW\", value = 1 }, { name = \"HIGH\", value = 5 }]",
                ),
            ]),
        ),
        (
            "narrow_field",
            owned(&[(
                "types/radio.toml",
                "name = \"LEVEL\"\nbits = \"6:4\"\nclass = \"plain\"\nwrite-range = { min = 1, max = 5 }",
                "name = \"LEVEL\"\nbits = \"6:4\"\nclass = \"plain\"\n\
             values = [{ name = \"LOW\", value = 1 }, { name = \"HIGH\", value = 6 }]",
            )]),
        ),
        (
            "open_dictionary",
            owned(&[
                (
                    "types/radio.toml",
                    "",
                    "[[dictionaries]]\nname = \"RATE\"\n\
             description = \"A rate byte with two named values.\"\nwidth = 8\n\
             values = [{ name = \"ORDINARY\", value = 0x80, sources = [\"SRC_HEADER\"] }, \
             { name = \"EXTENDED\", value = 0xa0, sources = [\"SRC_HEADER\"] }]\n\
             sources = [\"SRC_HEADER\"]\n",
                ),
                (
                    "types/radio.toml",
                    "name = \"ARGUMENT\"\nbits = \"15:8\"\nclass = \"write-only\"",
                    "name = \"ARGUMENT\"\nbits = \"15:8\"\nclass = \"write-only\"\nvalues = { dictionary = \"RATE\" }",
                ),
            ]),
        ),
    ]
}

fn owned(edits: &[(&'static str, &str, &str)]) -> Vec<Edit> {
    edits
        .iter()
        .map(|(path, from, to)| (*path, (*from).to_owned(), (*to).to_owned()))
        .collect()
}

/// [`SHAPES`] with `more` edits on top.
fn shapes_with(more: &[(&'static str, &str, &str)]) -> Vec<Edit> {
    let mut edits = owned(SHAPES);
    edits.extend(owned(more));
    edits
}

/// The fixed image of `mask_and_clear_events` set to `image`.
fn fixed_image(image: u32) -> Vec<Edit> {
    vec![(
        "policy.toml",
        "value = 0x00000003\nmasks = \"RADIO0.RAD_ENABLE\"".to_owned(),
        format!("value = {image}\nmasks = \"RADIO0.RAD_ENABLE\""),
    )]
}

/// `RAD_VAGUE` read-observed, with `sibling` fields beside it.
fn read_observed(sibling: &str) -> Vec<Edit> {
    let mut edits = owned(READ_OBSERVED);
    if let Some((_, _, to)) = edits.first_mut() {
        to.push_str(sibling);
    }
    edits
}

/// The counter's `STEP` an array of one field a hart, on `harts` harts.
fn symbolic_harts(harts: u32) -> Vec<Edit> {
    let mut edits = owned(&[(
        "types/counter.toml",
        "name = \"STEP\"",
        "name = \"STEP%s\"\ndim = { count = \"harts\", stride = 4 }",
    )]);
    edits.push(("platform.toml", String::new(), synthetic::platform(harts)));
    edits
}

/// The fixture with the shapes the review of the first renderer found
/// mishandled and the hardware facts of the second: a command word with a
/// write-one-to-clear lane, a reserved bit beside write-one-to-clear
/// fields, a whole-word image behind a masks proof, a write-only field no
/// write may leave zero, a pointer's high field, a doorbell, a FIFO in a
/// repeated group, a shared array and a wide shared trigger.
const SHAPES: &[(&str, &str, &str)] = &[
    (
        "types/radio.toml",
        "[[registers.fields]]\nname = \"CFG\"\nbits = \"7:4\"\nclass = \"plain\"",
        "[[registers.fields]]\nname = \"CFG\"\nbits = \"7:4\"\nclass = \"plain\"\n\n[[registers.fields]]\nname = \"EVENT\"\nbits = \"8\"\nclass = \"write-one-to-clear\"",
    ),
    (
        "types/radio.toml",
        "name = \"RAD_STATUS\"\noffset = 0x08\n",
        "name = \"RAD_STATUS\"\noffset = 0x08\nreserved = { mask = 0x80000000, sources = [\"SRC_HEADER\"] }\n",
    ),
    (
        "types/radio.toml",
        "name = \"ARGUMENT\"\nbits = \"15:8\"\nclass = \"write-only\"",
        "name = \"ARGUMENT\"\nbits = \"15:8\"\nclass = \"write-only\"\nwrite-range = { min = 1, max = 255 }",
    ),
    (
        "types/radio.toml",
        "[[registers]]\nname = \"RAD_HALF%s\"",
        "[[registers]]\nname = \"RAD_LOW\"\noffset = 0x68\n\n[[registers.fields]]\nname = \"ADDRESS\"\nbits = \"15:0\"\nclass = \"plain\"\npointer = { points-to = \"RX_DESCRIPTOR\", placement = \"dma-window\", encoding = { width = 16, shift = 0, low-bits = true, high-field = \"RAD_HIGH.ADDRESS_HIGH\" }, sources = [\"SRC_DRIVER\"] }\n\n[[registers]]\nname = \"RAD_HIGH\"\noffset = 0x6c\n\n[[registers.fields]]\nname = \"ADDRESS_HIGH\"\nbits = \"31:16\"\nclass = \"plain\"\n\n[[registers]]\nname = \"RAD_RXCTL\"\noffset = 0x78\n\n[[registers.fields]]\nname = \"APPEND\"\nbits = \"0\"\nclass = \"self-clearing\"\n\n[[registers.fields]]\nname = \"WALK\"\nbits = \"31\"\nclass = \"plain\"\n\n[[registers]]\nname = \"RAD_HALF%s\"",
    ),
    (
        "types/radio.toml",
        "name = \"CNT\"\noffset = 0x4\n",
        "name = \"CNT\"\noffset = 0x4\nfifo = { sources = [\"SRC_HEADER\"] }\n",
    ),
    (
        "types/radio.toml",
        "[[commands]]",
        "[[doorbells]]\nregister = \"RAD_RXCTL\"\nfield = \"APPEND\"\nsources = [\"SRC_DRIVER\"]\n\n[[commands]]",
    ),
    (
        "types/counter.toml",
        "name = \"UPDATE\"\nbits = \"0\"",
        "name = \"UPDATE\"\nbits = \"3:0\"",
    ),
    (
        "types/counter.toml",
        "name = \"LATCH\"\noffset = 0x0c\n",
        "name = \"LATCH%s\"\noffset = 0x0c\ndim = { count = 2, stride = 4 }\n",
    ),
    (
        "policy.toml",
        "\"RAD_CH%s.CONF\", \"RAD_CH1.CNT\"]",
        "\"RAD_CH%s.CONF\", \"RAD_CH%s.CNT\", \"RAD_LOW\", \"RAD_HIGH\", \"RAD_RXCTL\"]",
    ),
    (
        "policy.toml",
        "registers = [\"RAD_HALF%s\", \"RAD_CH0.CNT\"]",
        "registers = [\"RAD_HALF%s\"]",
    ),
    (
        "policy.toml",
        "\"RAD_HALF%s\", \"RAD_STATE\", \"RAD_CH%s.CONF\", \"RAD_CH%s.CNT\"]",
        "\"RAD_HALF%s\", \"RAD_STATE\", \"RAD_CH%s.CONF\", \"RAD_CH%s.CNT\", \"RAD_LOW\", \"RAD_HIGH\", \"RAD_RXCTL\"]",
    ),
    (
        "policy.toml",
        "registers = [\"COUNT\", \"UPDATE\", \"LATCH\"]",
        "registers = [\"COUNT\", \"UPDATE\", \"LATCH%s\"]",
    ),
    (
        "policy.toml",
        "masks = \"RADIO0.RAD_ENABLE\"\n",
        "masks = \"RADIO0.RAD_ENABLE\"\nwhole-word = true\n",
    ),
];

const READ_OBSERVED: &[(&str, &str, &str)] = &[(
    "types/radio.toml",
    "class = \"unknown\"",
    "class = \"read-observed\"",
)];

/// The fixture with a second source of `RADIO0`, both served by its
/// handler's part through one bank.
const TWO_SOURCES: &[(&str, &str, &str)] = &[
    (
        "chip.toml",
        "interrupt-sources = { count = 3,",
        "interrupt-sources = { count = 4,",
    ),
    (
        "chip.toml",
        "[[interrupts]]\nname = \"RADIO1_INTR\"",
        "[[interrupts]]\nname = \"RADIO0_NRT_INTR\"\nsource = 3\ninstance = \"RADIO0\"\noutput = \"NRT\"\nsources = [\"SRC_HEADER\"]\n\n[[interrupts]]\nname = \"RADIO1_INTR\"",
    ),
    (
        "chip.toml",
        "source = 0\ninstance = \"RADIO0\"",
        "source = 0\ninstance = \"RADIO0\"\noutput = \"MAIN\"",
    ),
    (
        "chip.toml",
        "source = 1\ninstance = \"RADIO1\"",
        "source = 1\ninstance = \"RADIO1\"\noutput = \"MAIN\"",
    ),
    (
        "types/radio.toml",
        "[review]\nsources = [\"SRC_HEADER\"]",
        "[[interrupt-outputs]]\nname = \"MAIN\"\ndescription = \"The block's interrupt.\"\nsources = [\"SRC_HEADER\"]\n\n[[interrupt-outputs]]\nname = \"NRT\"\ndescription = \"The same without a deadline.\"\nsources = [\"SRC_HEADER\"]\n\n[review]\nsources = [\"SRC_HEADER\"]",
    ),
    (
        "policy.toml",
        "interrupt = \"RADIO0_INTR\"",
        "interrupt = [\"RADIO0_INTR\", \"RADIO0_NRT_INTR\"]",
    ),
];

/// The chip's definitions: a dictionary `GATE` and a flag set `STATE_MAP`
/// of three flags in four bits, bit 3 named by none.
const DEFINITIONS: &str = "[[dictionaries]]\nname = \"GATE\"\n\
    description = \"A gate that is closed or open.\"\nwidth = 1\n\
    values = [{ name = \"CLOSED\", value = 0, sources = [\"SRC_HEADER\"] }, \
    { name = \"OPEN\", value = 1, sources = [\"SRC_HEADER\"] }]\n\
    sources = [\"SRC_HEADER\"]\n\n[[flags]]\nname = \"STATE_MAP\"\nflag = \"STATE\"\n\
    description = \"The states a clock stays on in.\"\nwidth = 4\n\
    bits = [{ name = \"SLEEP\", bit = 0, sources = [\"SRC_HEADER\"] }, \
    { name = \"MODEM\", bit = 1, sources = [\"SRC_HEADER\"] }, \
    { name = \"ACTIVE\", bit = 2, sources = [\"SRC_HEADER\"] }]\n\
    sources = [\"SRC_HEADER\"]\n";

/// A two-byte element and an array of four of it.
const PAIR: &str = r#"[layout]
name = "PAIR"
description = "Two bytes."
size = 2
align = 1

[layout.review]
sources = ["SRC_HEADER"]
provenance = "reviewed"
accuracy = "exact"
completeness = "complete"
naming = "descriptive"

[[layout.bytes]]
name = "LOW"
offset = 0
size = 1
access = "owned"

[[layout.bytes.fields]]
name = "LOW_VALUE"
bits = "7:0"
writer = "cpu"
description = "The low byte."

[[layout.bytes]]
name = "HIGH"
offset = 1
size = 1
access = "owned"

[[layout.bytes.fields]]
name = "HIGH_VALUE"
bits = "7:0"
writer = "cpu"
description = "The high byte."
"#;

const PAIRS: &str = r#"[layout]
name = "PAIRS"
description = "Four pairs."
size = 8
align = 1

[layout.review]
sources = ["SRC_HEADER"]
provenance = "reviewed"
accuracy = "exact"
completeness = "complete"
naming = "descriptive"

[layout.array]
element = "PAIR"
count = 4
"#;

const UNIT_TYPE: &str = r#"[type]
name = "PULSE"
description = "A synthetic pulse counter."
sources = ["SRC_HEADER"]

[review]
sources = ["SRC_HEADER"]
provenance = "imported"
accuracy = "exact"
completeness = "complete"
naming = "vendor"

[[registers]]
name = "RECORD"
offset = 0x0

[[registers.fields]]
name = "VALUE"
bits = "31:0"
class = "plain"
carries = ["PULSE_RECORD.CONTROL"]

[[registers]]
name = "TAG"
offset = 0x4

[[registers.fields]]
name = "BEFORE"
bits = "7:0"
class = "plain"

[[registers.fields]]
name = "LOW"
bits = "15:8"
class = "plain"
carries = ["PAIR.LOW"]

[[registers]]
name = "HEAD"
offset = 0x8

[[registers.fields]]
name = "NODE"
bits = "31:0"
class = "plain"
pointer = { points-to = "NODE", placement = "dma-window", encoding = { width = 32, shift = 0 }, sources = ["SRC_HEADER"] }

[[registers]]
name = "NEXT"
offset = 0xc

[[registers.fields]]
name = "NODE_LOW"
bits = "19:0"
class = "plain"
pointer = { points-to = "NODE", placement = "dma-window", encoding = { width = 20, shift = 0, low-bits = true, high-field = "WINDOW.NODE_HIGH" }, sources = ["SRC_HEADER"] }

[[registers.fields]]
name = "GO"
bits = "31"
class = "plain"

[[registers]]
name = "WINDOW"
offset = 0x10

[[registers.fields]]
name = "NODE_HIGH"
bits = "31:20"
class = "plain"
"#;

const UNIT_DIVISION: &str = r#"[inputs]
sources = ["SRC_HEADER"]

[[divisions]]
name = "Driver"
description = "The record's words."
registers = ["RECORD", "TAG", "HEAD", "NEXT", "WINDOW"]
sources = ["SRC_HEADER"]
"#;

const RECORD: &str = r#"[layout]
name = "PULSE_RECORD"
description = "What the counter leaves of a pulse."
size = 4
align = 4

[layout.review]
sources = ["SRC_HEADER"]
provenance = "reviewed"
accuracy = "exact"
completeness = "complete"
naming = "descriptive"

[[layout.words]]
name = "CONTROL"
offset = 0
access = "shared"

[[layout.words.fields]]
name = "COUNT"
bits = "19:12"
writer = "cpu"
description = "The count."
"#;

const NODE: &str = r#"[layout]
name = "NODE"
description = "A buffer and the node after it."
size = 12
align = 4
placement = ["dma-window"]

[layout.review]
sources = ["SRC_HEADER"]
provenance = "reviewed"
accuracy = "exact"
completeness = "complete"
naming = "descriptive"

[[layout.words]]
name = "STATE"
offset = 0
access = "shared"

[[layout.words.fields]]
name = "OWNED"
bits = "31"
writer = "cpu"
description = "The hardware has it."

[[layout.words]]
name = "BUFFER"
offset = 4
access = "shared"

[[layout.words.fields]]
name = "ADDRESS"
bits = "31:0"
writer = "cpu"
placement = ["dma-window"]
description = "The buffer."

[[layout.words]]
name = "NEXT"
offset = 8
access = "shared"

[[layout.words.fields]]
name = "ADDRESS"
bits = "31:0"
writer = "cpu"
points-to = "NODE"
description = "The next node."
"#;

const RING: &str = r#"[layout]
name = "RING"
description = "Two nodes."
size = 24
align = 4
placement = ["dma-window"]

[layout.review]
sources = ["SRC_HEADER"]
provenance = "reviewed"
accuracy = "exact"
completeness = "complete"
naming = "descriptive"

[layout.array]
element = "NODE"
count = 2
"#;
