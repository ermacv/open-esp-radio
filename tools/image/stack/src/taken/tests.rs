#![allow(clippy::unwrap_used, reason = "test code")]
use super::*;
use object::write::{
    Object as Writer, Relocation as WriteRelocation, StandardSection, Symbol as WriteSymbol,
    SymbolSection,
};
use object::{Architecture, BinaryFormat, Endianness, SymbolFlags, SymbolKind, SymbolScope};
use serde_json::{Value, json};

/// A relocatable RV32 object: `outlined` (`mv a7, a5; jr t0`) and `caller`
/// (`auipc t0; jalr t0, t0` to it under `R_RISCV_CALL_PLT`, then `ret`).
fn archive() -> Vec<u8> {
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = writer.section_id(StandardSection::Text);
    let mut ids = Vec::new();
    let mut offset = 0u64;
    for (name, words) in [
        ("outlined", &[0x0007_8893u32, 0x0002_8067][..]),
        ("caller", &[0x0000_0297, 0x0002_82e7, 0x0000_8067][..]),
    ] {
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        writer.append_section_data(text, &code, 2);
        ids.push(writer.add_symbol(WriteSymbol {
            name: name.as_bytes().to_vec(),
            value: offset,
            size: code.len() as u64,
            kind: SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        }));
        offset += code.len() as u64;
    }
    writer
        .add_relocation(
            text,
            WriteRelocation {
                offset: 8,
                symbol: ids[0],
                addend: 0,
                flags: object::RelocationFlags::Elf {
                    r_type: oer_tools_analysis_elf::rv32::R_RISCV_CALL_PLT,
                },
            },
        )
        .unwrap();
    writer.write().unwrap()
}

/// Files held in memory, by path.
#[derive(Default)]
struct Held(BTreeMap<PathBuf, Vec<u8>>);

impl Held {
    fn put(&mut self, path: &str, bytes: Vec<u8>) {
        self.0.insert(PathBuf::from(path), bytes);
    }
}

impl Files for Held {
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        self.0
            .get(path)
            .cloned()
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
    }
}

const LIST: &str = "/deps/image-1.taken-link.json";

/// A sidecar of `crate_name` naming `hash`, with the lists of `lists`.
fn sidecar(crate_name: &str, hash: Option<&str>, lists: Value) -> Vec<u8> {
    let mut sidecar = json!({
        "schema": SIDECAR_SCHEMA,
        "crate_hash": hash,
        "metadata_hash": "m",
        "driver_id": "driver",
        "crate_name": crate_name,
        "sysroot_crates": [],
        "instances": [],
        "edges": [],
        "bodiless": [],
        "targets": [],
        "calls": [],
        "retypings": [],
        "refusals": [],
        "errors": [],
    });
    for (name, list) in lists.as_object().unwrap() {
        sidecar[name] = list.clone();
    }
    serde_json::to_vec(&sidecar).unwrap()
}

/// A link of `image` (a binary) and `library` (hash `h1`), with `core`'s
/// archive.
fn link() -> Held {
    let mut held = Held::default();
    held.put(
        LIST,
        serde_json::to_vec(&json!({
            "schema": LIST_SCHEMA,
            "driver_id": "driver",
            "crates": [
                {"name": "image", "hash": null, "sidecar": "/deps/image-1.taken.json", "archive": null},
                {"name": "library", "hash": "h1", "sidecar": "/deps/library-2.taken.json", "archive": null},
                {"name": "core", "hash": "c", "sidecar": null, "archive": "/sysroot/libcore.rlib"},
            ],
        }))
        .unwrap(),
    );
    held.put(
        "/deps/image-1.taken.json",
        sidecar(
            "image",
            None,
            json!({
                "instances": [
                    {"symbol": "main", "generated": "generated"},
                    {"symbol": "shared", "generated": "not-generated"},
                ],
                "edges": [
                    {"caller": "main", "callee": "shared"},
                    {"caller": "main", "callee": "caller"},
                    {"caller": "main", "callee": "helper"},
                ],
                // `helper` is another unit's body; `caller` is the archive's.
                "bodiless": [
                    {"symbol": "helper", "kind": "item"},
                    {"symbol": "caller", "kind": "item"},
                ],
                "targets": [{"symbol": "main", "form": "reify", "class": {"kind": "pointer", "signature": "fn()"}, "by": "image"}],
                "errors": ["a callee"],
            }),
        ),
    );
    held.put(
        "/deps/library-2.taken.json",
        sidecar(
            "library",
            Some("h1"),
            json!({
                "instances": [
                    {"symbol": "shared", "generated": "generated"},
                    {"symbol": "helper", "generated": "generated"},
                ],
                "edges": [{"caller": "main", "callee": "shared"}],
                "targets": [{"symbol": "main", "form": "reify", "class": {"kind": "pointer", "signature": "fn()"}, "by": "image"}],
            }),
        ),
    );
    held.put("/sysroot/libcore.rlib", archive());
    held
}

fn fact_of(held: &Held) -> Fact {
    assemble(
        Path::new(LIST),
        held,
        target_set("riscv32imac-unknown-none-elf").unwrap(),
    )
    .unwrap()
}

fn symbols<'a>(names: impl Iterator<Item = &'a String>) -> Vec<&'a str> {
    names.map(String::as_str).collect()
}

#[test]
fn the_list_is_found_beside_the_links_output() {
    assert_eq!(
        list_path(Path::new("/deps/image-1")),
        Path::new("/deps/image-1.taken-link.json")
    );
}

#[test]
fn the_units_lists_are_merged_and_a_body_is_generated_where_any_unit_generates_it() {
    let fact = fact_of(&link());
    assert_eq!(
        fact.instances,
        [
            Read {
                symbol: "helper".into(),
                generated: Generation::Generated
            },
            Read {
                symbol: "main".into(),
                generated: Generation::Generated
            },
            Read {
                symbol: "shared".into(),
                generated: Generation::Generated
            },
        ]
    );
    // A union: the edge both units hold is one.
    assert_eq!(fact.edges.len(), 3);
    assert_eq!(fact.targets.len(), 1);
    assert_eq!(fact.errors, ["image: a callee"]);
    assert_eq!(fact.units.len(), 3);
    assert_eq!(fact.missing().count(), 0);
}

#[test]
fn a_callee_no_unit_read_is_read_in_the_archives() {
    let fact = fact_of(&link());
    // `helper` has a body in another unit: not bodiless.
    assert_eq!(
        fact.bodiless,
        [Bodiless {
            symbol: "caller".into(),
            kind: BodilessKind::Item
        }]
    );
    // `caller` is read in the archive, and what it calls with it.
    assert_eq!(
        symbols(fact.prebuilt.read.iter().map(|read| &read.symbol)),
        ["caller", "outlined"]
    );
    assert!(fact.prebuilt.missing.is_empty());
}

#[test]
fn a_sidecar_that_names_another_hash_is_a_missing_unit_with_why() {
    let mut held = link();
    held.put(
        "/deps/library-2.taken.json",
        sidecar("library", Some("h0"), json!({})),
    );
    let fact = fact_of(&held);
    let missing: Vec<&Unit> = fact.missing().collect();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].name, "library");
    assert_eq!(missing[0].file, Path::new("/deps/library-2.taken.json"));
    assert!(
        matches!(&missing[0].coverage, Coverage::Missing { why } if why.contains("h1")),
        "{missing:?}"
    );
    // Its facts are not in the fact: `helper` is bodiless now.
    assert!(fact.bodiless.iter().any(|callee| callee.symbol == "helper"));
}

#[test]
fn a_missing_unreadable_or_foreign_sidecar_is_a_missing_unit() {
    // Missing.
    let mut held = link();
    held.0.remove(Path::new("/deps/library-2.taken.json"));
    assert_eq!(
        symbols(fact_of(&held).missing().map(|unit| &unit.name)),
        ["library"]
    );
    // Unreadable.
    let mut held = link();
    held.put("/deps/library-2.taken.json", b"{".to_vec());
    assert_eq!(
        symbols(fact_of(&held).missing().map(|unit| &unit.name)),
        ["library"]
    );
    // Of another driver.
    let mut held = link();
    let mut other: Value =
        serde_json::from_slice(&sidecar("library", Some("h1"), json!({}))).unwrap();
    other["driver_id"] = json!("another");
    held.put(
        "/deps/library-2.taken.json",
        serde_json::to_vec(&other).unwrap(),
    );
    assert_eq!(
        symbols(fact_of(&held).missing().map(|unit| &unit.name)),
        ["library"]
    );
    // Of another schema.
    let mut held = link();
    other["driver_id"] = json!("driver");
    other["schema"] = json!(2);
    held.put(
        "/deps/library-2.taken.json",
        serde_json::to_vec(&other).unwrap(),
    );
    assert_eq!(
        symbols(fact_of(&held).missing().map(|unit| &unit.name)),
        ["library"]
    );
    // The toolchain's archive.
    let mut held = link();
    held.0.remove(Path::new("/sysroot/libcore.rlib"));
    assert_eq!(
        symbols(fact_of(&held).missing().map(|unit| &unit.name)),
        ["core"]
    );
}

#[test]
fn the_links_own_crate_has_no_hash_to_check() {
    let mut held = link();
    // Whatever hash the binary's sidecar names, the list asks none.
    held.put(
        "/deps/image-1.taken.json",
        sidecar("image", Some("any"), json!({})),
    );
    assert_eq!(fact_of(&held).missing().count(), 0);
}

#[test]
fn a_missing_list_is_the_one_missing_unit() {
    let mut held = link();
    held.0.remove(Path::new(LIST));
    let fact = fact_of(&held);
    assert_eq!(
        symbols(fact.missing().map(|unit| &unit.name)),
        ["the link's list"]
    );
    assert_eq!(fact.units.len(), 1);
    assert!(fact.instances.is_empty());
}

#[test]
fn a_fact_reads_back_as_it_was_written() {
    let fact = fact_of(&link());
    let again: Fact = serde_json::from_slice(&serde_json::to_vec(&fact).unwrap()).unwrap();
    assert_eq!(again, fact);
}

#[test]
fn the_targets_set_is_its_letters_alone() {
    use oer_tools_analysis_riscv_decode::Extensions;
    let set = target_set("riscv32imafc-unknown-none-elf").unwrap();
    for held in [Extensions::M, Extensions::A, Extensions::F, Extensions::C] {
        assert!(set.contains(held));
    }
    for beyond in [Extensions::ZCB, Extensions::ZCMP, Extensions::ZBA] {
        assert!(!set.contains(beyond));
    }
    assert!(
        target_set("riscv32imac-unknown-none-elf")
            .unwrap()
            .contains(Extensions::C)
    );
    assert!(
        !target_set("riscv32imac-unknown-none-elf")
            .unwrap()
            .contains(Extensions::F)
    );
    assert!(target_set("thumbv7em-none-eabi").is_err());
}
