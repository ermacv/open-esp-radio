#![allow(clippy::unwrap_used, reason = "test code")]
use super::*;
use object::write::{
    Object as Writer, Relocation as WriteRelocation, StandardSection, Symbol as WriteSymbol,
    SymbolSection,
};
use object::{Architecture, BinaryFormat, Endianness, SymbolFlags, SymbolKind, SymbolScope};
use oer_tools_image_taken::{Linked, List, Sidecar, Source};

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

fn read(symbol: &str, generated: Generation) -> Read {
    Read {
        symbol: symbol.into(),
        generated,
    }
}

fn edge(caller: &str, callee: &str) -> Edge {
    Edge {
        caller: caller.into(),
        callee: callee.into(),
    }
}

fn reified(symbol: &str) -> Target {
    Target {
        symbol: symbol.into(),
        form: Form::Reify,
        class: Class::Pointer {
            signature: "fn()".into(),
        },
        by: "image".into(),
    }
}

/// The sidecar of `taken`'s crate naming `hash`, as the wrapper writes it.
fn sidecar(hash: Option<&str>, taken: oer_tools_image_taken::Taken) -> Vec<u8> {
    serde_json::to_vec(&Sidecar {
        schema: SIDECAR_SCHEMA,
        crate_hash: hash.map(str::to_owned),
        metadata_hash: "m".into(),
        driver_id: "driver".into(),
        taken,
    })
    .unwrap()
}

fn taken_of(crate_name: &str) -> oer_tools_image_taken::Taken {
    oer_tools_image_taken::Taken {
        crate_name: crate_name.into(),
        ..oer_tools_image_taken::Taken::default()
    }
}

fn linked(name: &str, hash: Option<&str>, source: Source) -> Linked {
    Linked {
        name: name.into(),
        hash: hash.map(str::to_owned),
        source,
    }
}

/// A link of `image` (a binary) and `library` (hash `h1`), with `core`'s
/// archive.
fn link() -> Held {
    let mut held = Held::default();
    let list = List {
        schema: LIST_SCHEMA,
        driver_id: "driver".into(),
        crates: Vec::from([
            linked(
                "image",
                None,
                Source::Sidecar {
                    path: "/deps/image-1.taken.json".into(),
                },
            ),
            linked(
                "library",
                Some("h1"),
                Source::Sidecar {
                    path: "/deps/library-2.taken.json".into(),
                },
            ),
            linked(
                "core",
                Some("c"),
                Source::Archive {
                    path: "/sysroot/libcore.rlib".into(),
                },
            ),
        ]),
    };
    held.put(LIST, serde_json::to_vec(&list).unwrap());
    held.put(
        "/deps/image-1.taken.json",
        sidecar(
            None,
            oer_tools_image_taken::Taken {
                instances: BTreeSet::from([
                    read("main", Generation::Generated),
                    read("shared", Generation::NotGenerated),
                ]),
                edges: BTreeSet::from([
                    edge("main", "shared"),
                    edge("main", "caller"),
                    edge("main", "helper"),
                ]),
                // `helper` is another unit's body; `caller` is the archive's.
                bodiless: BTreeSet::from([
                    Bodiless {
                        symbol: "helper".into(),
                        kind: BodilessKind::Item,
                    },
                    Bodiless {
                        symbol: "caller".into(),
                        kind: BodilessKind::Item,
                    },
                ]),
                targets: BTreeSet::from([reified("main")]),
                errors: BTreeSet::from(["a callee".to_owned()]),
                ..taken_of("image")
            },
        ),
    );
    held.put(
        "/deps/library-2.taken.json",
        sidecar(
            Some("h1"),
            oer_tools_image_taken::Taken {
                instances: BTreeSet::from([
                    read("shared", Generation::Generated),
                    read("helper", Generation::Generated),
                ]),
                edges: BTreeSet::from([edge("main", "shared")]),
                targets: BTreeSet::from([reified("main")]),
                ..taken_of("library")
            },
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
        sidecar(Some("h0"), taken_of("library")),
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
    // Of another driver, and of another schema.
    for change in [
        (|sidecar: &mut Sidecar| sidecar.driver_id = "another".into()) as fn(&mut Sidecar),
        |sidecar: &mut Sidecar| sidecar.schema = 2,
    ] {
        let mut held = link();
        let mut other: Sidecar =
            serde_json::from_slice(&sidecar(Some("h1"), taken_of("library"))).unwrap();
        change(&mut other);
        held.put(
            "/deps/library-2.taken.json",
            serde_json::to_vec(&other).unwrap(),
        );
        assert_eq!(
            symbols(fact_of(&held).missing().map(|unit| &unit.name)),
            ["library"]
        );
    }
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
        sidecar(Some("any"), taken_of("image")),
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
fn a_list_of_another_schema_is_the_one_missing_unit_with_why() {
    let mut held = link();
    let mut list: List = serde_json::from_slice(&held.0[Path::new(LIST)]).unwrap();
    list.schema = LIST_SCHEMA + 1;
    held.put(LIST, serde_json::to_vec(&list).unwrap());
    let fact = fact_of(&held);
    assert_eq!(fact.units.len(), 1);
    let unit = &fact.units[0];
    assert_eq!(unit.name, "the link's list");
    assert_eq!(unit.file, Path::new(LIST));
    assert!(
        matches!(&unit.coverage, Coverage::Missing { why } if why.contains("schema")),
        "{unit:?}"
    );
    // None of the listed sidecars is read.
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
