use super::*;
use serde_json::json;

fn refused(declared: &Value) -> String {
    Declared::of("image", Some(declared))
        .expect_err("the table is refused")
        .to_string()
}

/// A key beside the table's own is refused, whatever it lies beside, and the refusal says what there is.
#[test]
fn a_key_that_nobody_knows_is_refused_with_the_keys_that_there_are() {
    let error = refused(&json!({ "hot": 1, "hots": 1 }));
    assert!(
        error.starts_with("image: `package.metadata.open-radio` has no key `hots`; it has "),
        "{error}"
    );
    for key in [
        "console",
        "instrumentation",
        "features",
        "harts",
        "sections",
        "hot",
        "installed-trap",
        "cached-polls",
        "flash-window",
        "stack-reviews",
        "radio",
        "panic-budget",
        "layer",
        "hil-scenario",
    ] {
        assert!(error.contains(&format!("`{key}`")), "{key}: {error}");
    }
}

/// And so is one inside a part, at every depth that has names of its own.
#[test]
fn a_key_that_nobody_knows_is_refused_at_every_depth() {
    let radio = json!({
        "receive-window": 4, "longest-chain": 6, "gathers": "beside-the-air", "ring": 8, "units-over-buffers": 2, "highest-format": "ht",
        "reciever-window": 4,
    });
    let review = json!([{ "symbols": ["s"], "source": "f", "reason": "r", "why": "w" }]);
    let trap = json!([{ "entry": "e", "installer": "i", "vector": "v" }]);
    for (declared, unknown, known) in [
        (
            json!({ "radio": radio }),
            "reciever-window",
            "receive-window",
        ),
        (
            json!({ "harts": { "boot": { "stak": {} } } }),
            "stak",
            "isr-stack",
        ),
        (
            json!({ "harts": { "boot": { "stack": { "byte": 16 } } } }),
            "byte",
            "margin-percent",
        ),
        (
            json!({ "features": { "trace": { "instrumentations": ["trace"] } } }),
            "instrumentations",
            "`instrumentation`",
        ),
        (json!({ "sections": { "txt": "sram" } }), "txt", "rodata"),
        (
            json!({ "sections": { "text": { "runs": "sram", "form": "psram" } } }),
            "sections.text",
            "from",
        ),
        (json!({ "stack-reviews": review }), "why", "reason"),
        (json!({ "installed-trap": trap }), "vector", "holder"),
        (
            json!({ "panic-budget": { "runtme": {} } }),
            "runtme",
            "bootstrap",
        ),
        (
            json!({ "panic-budget": { "runtime": { "haal": 1 } } }),
            "haal",
            "hal",
        ),
        (
            json!({ "instrumentation": ["traces"] }),
            "traces",
            "cpu-load",
        ),
    ] {
        let error = refused(&declared);
        assert!(error.contains(unknown), "{unknown}: {error}");
        assert!(error.contains(known), "{known}: {error}");
        assert!(error.starts_with("image: "), "{error}");
    }
}

/// What is no table is no declaration, and a package without one declares nothing.
#[test]
fn a_package_declares_a_table_or_nothing() {
    assert!(refused(&json!(["hot"])).contains("is a table"));
    let nothing = Declared::of("image", None).expect("nothing is declared");
    assert_eq!(nothing.console, console::Console::Text);
    assert!(nothing.harts.is_none() && nothing.budget.is_none() && nothing.radio.is_none());
}

/// What a package that no pipeline builds says of itself is known by name.
#[test]
fn the_other_readers_keys_are_known() {
    check(
        "library",
        &toml::toml! {
            layer = "sans-io"
            hil-scenario = true
        }
        .into(),
    )
    .expect("the keys are known");
}
