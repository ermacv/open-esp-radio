#![allow(clippy::unwrap_used, reason = "test code")]
use super::*;

fn pointer(signature: &str) -> Class {
    Class::Pointer {
        signature: signature.into(),
    }
}

fn sidecar() -> Sidecar {
    Sidecar {
        schema: SIDECAR_SCHEMA,
        crate_hash: Some("h1".into()),
        metadata_hash: "m".into(),
        driver_id: "driver".into(),
        taken: Taken {
            crate_name: "library".into(),
            targets: BTreeSet::from([Target {
                symbol: "f".into(),
                form: Form::Reify,
                class: pointer("fn(u32)"),
                by: "g".into(),
            }]),
            calls: BTreeSet::from([Call {
                instance: "g".into(),
                class: Class::Method {
                    method: "library::Speak::speak".into(),
                },
            }]),
            retypings: BTreeSet::from([Retyping {
                instance: "g".into(),
                from: pointer("fn(u32)"),
                to: pointer("fn(i32)"),
            }]),
            ..Taken::default()
        },
    }
}

#[test]
fn a_sidecar_reads_back_as_it_was_written() {
    let written = sidecar();
    let read: Sidecar = serde_json::from_slice(&serde_json::to_vec(&written).unwrap()).unwrap();
    assert_eq!(read, written);
}

#[test]
fn a_class_is_the_compilers_text_and_compares_as_a_value() {
    // In the file a class is its kind and the compiler's words.
    let text = serde_json::to_value(pointer("fn(u32)")).unwrap();
    assert_eq!(
        text,
        serde_json::json!({"kind": "pointer", "signature": "fn(u32)"})
    );
    // Read back, it is the same value; another signature is another class.
    let read: Class = serde_json::from_value(text).unwrap();
    assert_eq!(read, pointer("fn(u32)"));
    assert_ne!(read, pointer("fn(i32)"));
}

#[test]
fn a_list_reads_back_with_each_crates_source() {
    let written = List {
        schema: LIST_SCHEMA,
        driver_id: "driver".into(),
        crates: Vec::from([
            Linked {
                name: "image".into(),
                hash: None,
                source: Source::Sidecar {
                    path: "/deps/image-1.taken.json".into(),
                },
            },
            Linked {
                name: "core".into(),
                hash: Some("c".into()),
                source: Source::Archive {
                    path: "/sysroot/libcore.rlib".into(),
                },
            },
        ]),
    };
    let read: List = serde_json::from_slice(&serde_json::to_vec(&written).unwrap()).unwrap();
    assert_eq!(read, written);
}

#[test]
fn the_files_lie_beside_their_outputs() {
    assert_eq!(
        sidecar_path(Path::new("/deps/library-2")),
        Path::new("/deps/library-2.taken.json")
    );
    assert_eq!(
        list_path(Path::new("/deps/image-1")),
        Path::new("/deps/image-1.taken-link.json")
    );
}
