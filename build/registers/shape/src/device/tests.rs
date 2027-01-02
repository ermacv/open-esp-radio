//! A device read from its directory in memory: what it renders and what
//! it refuses.

use std::path::Path;

use oer_host_os_files::Memory;

use super::Device;

const SOURCES: &str = r#"
[[sources]]
id = "SRC"
description = "A header."
"#;

const TYPE: &str = r#"
[type]
name = "DIE"
description = "A synthetic die."
space = "byte-registers"
sources = ["SRC"]

[review]
sources = ["SRC"]
provenance = "imported"
accuracy = "exact"
completeness = "complete"
naming = "vendor"

[[registers]]
name = "MR2"
offset = 0x2
width = 8

[[registers.fields]]
name = "DENSITY"
values = [{ name = "MIB_16", value = 0x5 }]
bits = "2:0"
class = "read-only"

[[commands]]
name = "MODE_REGISTER_READ"
description = "Read a pair."
mode = "8D-8D-8D"
opcode = { bits = 16, value = 0x4040 }
address-bits = 32
dummy = "caller"
data = { direction = "in", bits = 16 }
sources = ["SRC"]

[[commands]]
name = "MODE_REGISTER_WRITE"
description = "Write a pair."
mode = "8D-8D-8D"
opcode = { bits = 16, value = 0xc0c0 }
address-bits = 32
dummy = 0
data = { direction = "out", bits = 16 }
sources = ["SRC"]
"#;

/// The device `DIE` at `/die` with its type `text`.
fn load(text: &str) -> Result<Device, String> {
    let fs = Memory::new();
    let put = |path: &str, text: &str| {
        fs.put(Path::new(path), text.as_bytes())
            .expect("memory takes it")
    };
    put("/die/facts/type.toml", text);
    put("/die/facts/sources.toml", SOURCES);
    Device::load(&fs, Path::new("/die")).map_err(|error| error.to_string())
}

fn refusal(from: &str, to: &str) -> String {
    assert!(TYPE.contains(from), "the edit applies: {from}");
    load(&TYPE.replacen(from, to, 1)).expect_err("refused")
}

#[test]
fn a_device_renders_its_registers_by_index_and_a_function_per_command() {
    let device = load(TYPE).expect("the device loads");
    assert_eq!(device.name(), "DIE");
    let output = device.render().expect("the device renders");
    assert!(
        output.contains("pub use oer_portable_bus_byte_registers::ByteIndex as Address;"),
        "{output}"
    );
    assert!(output.contains("pub mod registers {"), "{output}");
    assert!(
        output.contains("pub const ADDRESS: Address = Address::new(0x2);"),
        "{output}"
    );
    assert!(
        output.contains(
            "pub const DENSITY: Field<Density> = match <Field>::new(Address::new(0x2), 2, 0)"
        ),
        "{output}"
    );
    assert!(output.contains("Read-only:"), "{output}");
    assert!(
        output.contains(
            "pub const fn mode_register_read(address: u32, dummy: Dummy) -> Transaction<oer_portable_bus_contracts_command_port::OctalDdr> {"
        ),
        "{output}"
    );
    assert!(
        output.contains("opcode: Opcode::constant::<16, 0x4040>(),"),
        "{output}"
    );
    assert!(
        output.contains("data: Data::In {\nlast_bit: Index::constant::<15>(),\n},"),
        "{output}"
    );
    // A fixed dummy phase and an output word: the word is a parameter, the
    // dummy cycles are not.
    assert!(
        output
            .contains("pub const fn mode_register_write(address: u32, word: u32) -> Transaction<oer_portable_bus_contracts_command_port::OctalDdr> {"),
        "{output}"
    );
    assert!(
        output.contains("dummy: Dummy::constant::<0>(),"),
        "{output}"
    );
    // No dictionary of opcodes stands beside the commands.
    assert!(!output.contains("pub enum Command"), "{output}");
}

#[test]
fn a_citation_of_no_source_of_the_device_is_refused() {
    let error = refusal(
        "sources = [\"SRC\"]\n\n[[commands]]\nname = \"MODE_REGISTER_WRITE\"",
        "sources = [\"ELSEWHERE\"]\n\n[[commands]]\nname = \"MODE_REGISTER_WRITE\"",
    );
    assert!(error.contains("ELSEWHERE"), "{error}");
}

#[test]
fn a_device_s_registers_are_bytes_by_index_in_one_space() {
    let error = refusal("space = \"byte-registers\"", "space = \"mmio\"");
    assert!(error.contains("not mmio"), "{error}");
    let error = refusal("offset = 0x2\nwidth = 8", "offset = 0x2\nwidth = 16");
    assert!(error.contains("8 bits wide"), "{error}");
    let error = refusal("bits = \"2:0\"", "bits = \"8:6\"");
    assert!(error.contains("past its byte"), "{error}");
    let error = refusal("value = 0x5 }", "value = 0x8 }");
    assert!(error.contains("does not fit"), "{error}");
}

#[test]
fn a_key_the_shape_does_not_know_is_refused() {
    // A read-safe epoch is the analog capture's: no device has one.
    let error = refusal(
        "offset = 0x2\nwidth = 8\n",
        "offset = 0x2\nwidth = 8\nread-safe = { epoch = \"booted\" }\n",
    );
    assert!(error.contains("read-safe"), "{error}");
}

#[test]
fn a_command_outside_what_a_transaction_holds_is_refused() {
    let error = refusal(
        "opcode = { bits = 16, value = 0x4040 }",
        "opcode = { bits = 8, value = 0x4040 }",
    );
    assert!(error.contains("opcode"), "{error}");
    let error = refusal(
        "address-bits = 32\ndummy = 0",
        "address-bits = 33\ndummy = 0",
    );
    assert!(error.contains("1 to 32 bits"), "{error}");
    let error = refusal("dummy = 0", "dummy = 65");
    assert!(error.contains("64 cycles"), "{error}");
    let error = refusal(
        "data = { direction = \"out\", bits = 16 }",
        "data = { direction = \"out\", bits = 33 }",
    );
    assert!(error.contains("1 to 32 bits"), "{error}");
    let error = refusal("mode = \"8D-8D-8D\"", "mode = \"1-1-1\"");
    assert!(error.contains("1-1-1"), "{error}");
}

#[test]
fn a_command_named_twice_is_refused() {
    let error = refusal(
        "name = \"MODE_REGISTER_WRITE\"",
        "name = \"MODE_REGISTER_READ\"",
    );
    assert!(error.contains("taken"), "{error}");
}

#[test]
fn a_command_that_cites_no_source_is_refused() {
    let error = refusal(
        "data = { direction = \"out\", bits = 16 }\nsources = [\"SRC\"]",
        "data = { direction = \"out\", bits = 16 }\nsources = []",
    );
    assert!(error.contains("MODE_REGISTER_WRITE"), "{error}");
    assert!(error.contains("cites no source"), "{error}");
}

#[test]
fn two_registers_at_one_index_are_refused() {
    let error = refusal(
        "[[registers]]\nname = \"MR2\"",
        "[[registers]]\nname = \"MR3\"\noffset = 0x2\nwidth = 8\n\n[[registers]]\nname = \"MR2\"",
    );
    assert!(error.contains("MR2"), "{error}");
    assert!(error.contains("another register's"), "{error}");
}

/// [`TYPE`] with a mapped access, its chip-select times and a speed row.
const MAPPED: &str = r#"
[mapped]
description = "The cache's access."
mode = "8D-8D-8D"
address-bits = 32
read = { name = "SYNC_READ", opcode = { bits = 16, value = 0x0000 }, dummy = "caller" }
write = { name = "SYNC_WRITE", opcode = { bits = 16, value = 0x8080 }, dummy = 2 }
sources = ["SRC"]

[chip-select]
setup = 4
hold = 4
hold-delay = 3
sources = ["SRC"]

[[speeds]]
name = "FAST"
description = "A fast clock."
dummy = { MODE_REGISTER_READ = 16, SYNC_READ = 34 }
fields = { "MR2.DENSITY" = 5 }
sources = ["SRC"]
"#;

fn mapped_refusal(from: &str, to: &str) -> String {
    let text = format!("{TYPE}{MAPPED}");
    assert!(text.contains(from), "the edit applies: {from}");
    load(&text.replacen(from, to, 1)).expect_err("refused")
}

#[test]
fn a_device_renders_its_mapped_access_chip_select_and_speed_rows() {
    let output = load(&format!("{TYPE}{MAPPED}"))
        .expect("the device loads")
        .render()
        .expect("the device renders");
    // The caller's dummy is a parameter; a fixed one is not.
    assert!(
        output.contains(
            "pub const fn access(sync_read: Dummy) -> MappedAccess<oer_portable_bus_contracts_command_port::OctalDdr> {"
        ),
        "{output}"
    );
    assert!(
        output.contains("address_last_bit: Index::constant::<31>(),"),
        "{output}"
    );
    assert!(
        output.contains(
            "write: MappedWrite::Command(MappedCommand {\nopcode: Opcode::constant::<16, 0x8080>(),\n\
             dummy: Dummy::constant::<2>(),\n})"
        ),
        "{output}"
    );
    assert!(
        output.contains("ChipSelectTiming::constant::<4, 4, 3>();"),
        "{output}"
    );
    assert!(
        output.contains("pub const FAST: Speed = Speed {"),
        "{output}"
    );
    assert!(
        output.contains("mode_register_read: Dummy::constant::<16>(),"),
        "{output}"
    );
    assert!(
        output.contains("sync_read: Dummy::constant::<34>(),"),
        "{output}"
    );
    assert!(
        output.contains("mr2_density: match super::registers::mr2::DENSITY.place(5) {"),
        "{output}"
    );
}

#[test]
fn a_memory_without_a_mapped_write_renders_none_for_it() {
    let output = load(&format!(
        "{TYPE}{}",
        MAPPED.replace(
            "write = { name = \"SYNC_WRITE\", opcode = { bits = 16, value = 0x8080 }, dummy = 2 }\n",
            ""
        )
    ))
    .expect("the device loads")
    .render()
    .expect("the device renders");
    assert!(output.contains("write: MappedWrite::None,"), "{output}");
    assert!(!output.contains("MappedWrite::Command"), "{output}");
}

#[test]
fn a_speed_states_the_dummy_of_each_caller_s_command_and_no_other() {
    let missing = mapped_refusal(
        "dummy = { MODE_REGISTER_READ = 16, SYNC_READ = 34 }",
        "dummy = { MODE_REGISTER_READ = 16 }",
    );
    assert!(missing.contains("caller's, and no other"), "{missing}");
    let fixed = mapped_refusal(
        "dummy = { MODE_REGISTER_READ = 16, SYNC_READ = 34 }",
        "dummy = { MODE_REGISTER_READ = 16, SYNC_READ = 34, SYNC_WRITE = 2 }",
    );
    assert!(fixed.contains("caller's, and no other"), "{fixed}");
    let long = mapped_refusal("SYNC_READ = 34 }", "SYNC_READ = 65 }");
    assert!(long.contains("at most 64 cycles"), "{long}");
}

#[test]
fn a_speed_s_codes_are_fields_of_the_device_that_hold_them() {
    let elsewhere = mapped_refusal("\"MR2.DENSITY\" = 5", "\"MR2.WIDTH\" = 5");
    assert!(elsewhere.contains("no field of the device"), "{elsewhere}");
    let wide = mapped_refusal("\"MR2.DENSITY\" = 5", "\"MR2.DENSITY\" = 8");
    assert!(wide.contains("does not fit it"), "{wide}");
    let second = format!(
        "{TYPE}{MAPPED}\n[[speeds]]\nname = \"SLOW\"\ndescription = \"A slow clock.\"\n\
         dummy = {{ MODE_REGISTER_READ = 8, SYNC_READ = 18 }}\nfields = {{}}\nsources = [\"SRC\"]\n"
    );
    let uneven = load(&second).expect_err("a row that sets other fields");
    assert!(uneven.contains("the same fields"), "{uneven}");
    let taken = load(&second.replace("name = \"SLOW\"", "name = \"FAST\""))
        .expect_err("two rows of one name");
    assert!(taken.contains("is taken"), "{taken}");
    let unsourced = mapped_refusal(
        "fields = { \"MR2.DENSITY\" = 5 }\nsources = [\"SRC\"]",
        "fields = { \"MR2.DENSITY\" = 5 }\nsources = []",
    );
    assert!(
        unsourced.contains("the speed cites no source"),
        "{unsourced}"
    );
}

#[test]
fn a_mapped_access_cites_a_source_and_names_commands_of_its_own() {
    let unsourced = mapped_refusal(
        "dummy = 2 }\nsources = [\"SRC\"]",
        "dummy = 2 }\nsources = []",
    );
    assert!(unsourced.contains("cites no source"), "{unsourced}");
    let taken = mapped_refusal("name = \"SYNC_WRITE\"", "name = \"MODE_REGISTER_WRITE\"");
    assert!(taken.contains("is taken"), "{taken}");
    let wide = mapped_refusal("value = 0x8080 }", "value = 0x18080 }");
    assert!(wide.contains("its opcode is 1 to 16 bits"), "{wide}");
    let address = mapped_refusal("address-bits = 32\nread", "address-bits = 33\nread");
    assert!(address.contains("1 to 32 bits"), "{address}");
    let long = mapped_refusal("dummy = 2 }", "dummy = 65 }");
    assert!(long.contains("at most 64 cycles"), "{long}");
}

#[test]
fn a_chip_select_s_times_are_one_to_thirty_two_cycles_and_cited() {
    let zero = mapped_refusal("setup = 4", "setup = 0");
    assert!(zero.contains("1 to 32 cycles"), "{zero}");
    let long = mapped_refusal("hold-delay = 3", "hold-delay = 33");
    assert!(long.contains("1 to 32 cycles"), "{long}");
    let unsourced = mapped_refusal(
        "hold-delay = 3\nsources = [\"SRC\"]",
        "hold-delay = 3\nsources = []",
    );
    assert!(unsourced.contains("cite no source"), "{unsourced}");
}

/// A flash of one edge: no registers, a read of the caller's length that
/// the cache may send too.
const FLASH: &str = r#"
[type]
name = "FLASH"
description = "A synthetic flash."
space = "byte-registers"
sources = ["SRC"]

[review]
sources = ["SRC"]
provenance = "imported"
accuracy = "exact"
completeness = "complete"
naming = "vendor"

[[commands]]
name = "DUAL_IO_READ"
description = "Read on two lines."
mode = "1S-2S-2S"
opcode = { bits = 8, value = 0xbb }
address-bits = 28
dummy = 2
data = { direction = "in", bits = "caller" }
mapped = true
sources = ["SRC"]
"#;

#[test]
fn a_flash_renders_its_read_of_the_caller_s_length_and_its_mapped_read() {
    let output = load(FLASH)
        .expect("the flash loads")
        .render()
        .expect("the flash renders");
    assert!(
        output.contains(
            "pub const fn dual_io_read(address: u32, last_bit: Index<{ oer_portable_bus_contracts_command_port::INPUT_WORDS * 32 }>) -> Transaction<oer_portable_bus_contracts_command_port::SpiMode> {"
        ),
        "{output}"
    );
    assert!(
        output.contains("mode: oer_portable_bus_contracts_command_port::SpiMode::DualIo,"),
        "{output}"
    );
    assert!(output.contains("data: Data::In { last_bit },"), "{output}");
    assert!(
        output.contains(
            "pub const fn dual_io_read() -> MappedAccess<oer_portable_bus_contracts_command_port::SpiMode> {"
        ),
        "{output}"
    );
    assert!(
        output.contains("address_last_bit: Index::constant::<27>(),"),
        "{output}"
    );
    assert!(output.contains("write: MappedWrite::None,"), "{output}");
}

#[test]
fn a_device_s_commands_are_of_one_kind_of_mode() {
    let text = format!(
        "{FLASH}\n[[commands]]\nname = \"OCTAL\"\ndescription = \"An octal command.\"\n\
         mode = \"8D-8D-8D\"\nopcode = {{ bits = 16, value = 0x4040 }}\ndummy = 0\n\
         sources = [\"SRC\"]\n"
    );
    let refused = load(&text).expect_err("a mix of modes");
    assert!(refused.contains("one kind of mode"), "{refused}");
}

#[test]
fn a_mapped_read_has_an_address_reads_and_fixes_its_dummy() {
    for (from, to) in [
        ("address-bits = 28\n", ""),
        ("dummy = 2\n", "dummy = \"caller\"\n"),
        ("data = { direction = \"in\", bits = \"caller\" }\n", ""),
    ] {
        assert!(FLASH.contains(from), "the edit applies: {from}");
        let refused = load(&FLASH.replacen(from, to, 1)).expect_err("refused");
        assert!(refused.contains("a mapped read has"), "{refused}");
    }
    let both = load(&format!(
        "{FLASH}{}",
        MAPPED.replace("8D-8D-8D", "1S-2S-2S")
    ))
    .expect_err("two statements of the mapped access");
    assert!(both.contains("states its mapped access once"), "{both}");
}

#[test]
fn only_a_read_s_length_is_the_caller_s() {
    let refused = load(&FLASH.replace("direction = \"in\"", "direction = \"out\""))
        .expect_err("an output of the caller's length");
    assert!(refused.contains("only a read's length"), "{refused}");
}
