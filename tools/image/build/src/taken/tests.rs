use super::*;
use object::write::{
    Object as Writer, Relocation as WriteRelocation, StandardSection, Symbol as WriteSymbol,
    SymbolSection,
};
use object::{Architecture, BinaryFormat, Endianness, SymbolFlags, SymbolKind, SymbolScope};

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

/// A unit whose sidecar is `facts`.
fn unit(target: &str, facts: Value) -> Unit {
    Unit {
        stage: "runtime".into(),
        package_id: format!("path+file:///x#{target}@0.1.0"),
        target: target.into(),
        features: Vec::new(),
        status: "checked".into(),
        facts: Some(facts),
        error: None,
    }
}

fn units() -> Vec<Unit> {
    Vec::from([
        unit(
            "image",
            serde_json::json!({
                "crate_name": "image",
                "sysroot_crates": [{"name": "core", "rlib": "/sysroot/libcore.rlib"}],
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
                "targets": [{"symbol": "main", "form": "reify"}],
                "calls": [],
                "retypings": [],
                "refusals": [],
                "errors": ["a callee"],
            }),
        ),
        unit(
            "library",
            serde_json::json!({
                "crate_name": "library",
                "sysroot_crates": [{"name": "core", "rlib": "/sysroot/libcore.rlib"}],
                "instances": [
                    {"symbol": "shared", "generated": "generated"},
                    {"symbol": "helper", "generated": "generated"},
                ],
                "edges": [{"caller": "main", "callee": "shared"}],
                "bodiless": [],
                "targets": [{"symbol": "main", "form": "reify"}],
                "calls": [],
                "retypings": [],
                "refusals": [],
                "errors": [],
            }),
        ),
    ])
}

/// The image's facts of `units`.
fn image_of(units: &[Unit]) -> Value {
    let archives = [("core".to_owned(), archive())];
    let set = crate::target_features::target_set("riscv32imac-unknown-none-elf").unwrap();
    serde_json::from_slice(&fact(units, &archives, set).unwrap()).unwrap()
}

/// The runtime's fact of `units`.
fn fact_of(units: &[Unit]) -> Value {
    image_of(units)["stages"]["runtime"].clone()
}

#[test]
fn the_units_lists_are_merged_and_a_body_is_generated_where_any_unit_generates_it() {
    let fact = fact_of(&units());
    assert_eq!(
        fact["instances"],
        serde_json::json!([
            {"symbol": "helper", "generated": true},
            {"symbol": "main", "generated": true},
            {"symbol": "shared", "generated": true},
        ])
    );
    // A union: the edge both units hold is one.
    assert_eq!(fact["edges"].as_array().unwrap().len(), 3);
    assert_eq!(fact["targets"].as_array().unwrap().len(), 1);
    assert_eq!(fact["errors"], serde_json::json!(["image: a callee"]));
    assert_eq!(
        fact["sysroot_crates"],
        serde_json::json!({"core": "/sysroot/libcore.rlib"})
    );
    assert_eq!(fact["units"].as_array().unwrap().len(), 2);
}

#[test]
fn a_callee_no_unit_read_is_read_in_the_archives() {
    let fact = fact_of(&units());
    // `helper` has a body in another unit: not bodiless.
    assert_eq!(
        fact["bodiless"],
        serde_json::json!([{"symbol": "caller", "kind": "item"}])
    );
    // `caller` is read in the archive, and what it calls with it.
    let read: Vec<&str> = fact["prebuilt"]["read"]
        .as_array()
        .unwrap()
        .iter()
        .map(|read| read["symbol"].as_str().unwrap())
        .collect();
    assert_eq!(read, ["caller", "outlined"]);
    assert_eq!(fact["prebuilt"]["missing"], serde_json::json!([]));
}

#[test]
fn a_unit_without_facts_is_kept_with_why() {
    let mut units = units();
    units.push(Unit {
        status: "missing taken facts".into(),
        facts: None,
        error: Some("taken facts predate the artifact".into()),
        ..unit("stale", Value::Null)
    });
    let fact = fact_of(&units);
    let stale = &fact["units"][2];
    assert_eq!(stale["status"], "missing taken facts");
    assert_eq!(stale["error"], "taken facts predate the artifact");
}

#[test]
fn each_stage_has_its_own_fact() {
    let mut units = units();
    // The library is the bootstrap's alone.
    units[1].stage = "bootstrap".into();
    let image = image_of(&units);
    assert_eq!(image["schema"], 1);
    let runtime = &image["stages"]["runtime"];
    let bootstrap = &image["stages"]["bootstrap"];
    assert_eq!(runtime["units"].as_array().unwrap().len(), 1);
    assert_eq!(bootstrap["units"].as_array().unwrap().len(), 1);
    // In the runtime, `helper` has no body: the bootstrap read it, not it.
    let bodiless: Vec<&str> = runtime["bodiless"]
        .as_array()
        .unwrap()
        .iter()
        .map(|callee| callee["symbol"].as_str().unwrap())
        .collect();
    assert_eq!(bodiless, ["caller", "helper"]);
    assert_eq!(
        runtime["instances"],
        serde_json::json!([
            {"symbol": "main", "generated": true},
            {"symbol": "shared", "generated": false},
        ])
    );
    assert_eq!(
        bootstrap["instances"],
        serde_json::json!([
            {"symbol": "helper", "generated": true},
            {"symbol": "shared", "generated": true},
        ])
    );
    // `helper` is in no archive: listed.
    assert_eq!(
        runtime["prebuilt"]["missing"],
        serde_json::json!(["helper"])
    );
}
