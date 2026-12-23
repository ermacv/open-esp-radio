//! A snapshot of named events with a consumed event of two lines; the rendering builds, so every line of the explanation stays documentation.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/snapshot_events.rs"));
}

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/snapshot_events.rs"));

#[test]
fn a_snapshot_samples_its_named_events_and_documents_its_consumed_event() {
    let rust = RENDERED;
    assert!(
        rust.contains("pub const EVENTS: u32 = 0x00000001;"),
        "{rust}"
    );
    // Every line of the explanation stays documentation.
}
