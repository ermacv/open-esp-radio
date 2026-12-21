//! A device read from its directory in memory: what it renders and what
//! it refuses.

use std::path::Path;

use oer_tools_os_durable::Memory;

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
        output.contains("pub use oer_portable_byte_registers::ByteIndex as Address;"),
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
            "pub const fn mode_register_read(address: u32, dummy: Dummy) -> Transaction {"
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
            .contains("pub const fn mode_register_write(address: u32, word: u32) -> Transaction {"),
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
