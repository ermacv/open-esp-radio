//! The committed outputs of the S31's register model, the PAC
//! (`chips/esp32s31/pac/src/generated.rs`) and the DMA-window linker
//! fragment (`chips/esp32s31/platform/layout/linker/dma-window.x`), are
//! the ones the generator renders from the model now: what
//! `cargo registers generate --check` compares.
//!
//! The checkout is the subject, read through `Host`. The generator renders
//! in memory and formats with the pinned `rustfmt` (`rust-toolchain.toml`):
//! the committed PAC is that program's output on our rendering, so the
//! test runs it, over memory files, and writes nothing.
#![allow(clippy::expect_used, reason = "test code: a test may panic")]

use std::path::Path;

use oer_tools_os_durable::{FileSystem as _, Host};
use oer_tools_registers_generate::{Outputs, render};

#[test]
fn the_committed_register_outputs_are_the_rendered_ones() {
    let root = Host
        .canonicalize(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
        .expect("the checkout's root");
    let rendered = render(
        oer_tools_os_process::Parent::test_owner(),
        &Host,
        &root,
        "esp32s31",
        oer_tools_os_process::deadline::Deadline::never(),
    )
    .expect("the S31 model renders");
    let outputs = Outputs::of(&root, "esp32s31");
    let committed = |path: &Path| {
        String::from_utf8(Host.read(path).expect("the committed output reads"))
            .expect("the committed output is text")
    };
    // The texts are compared without printing them: the PAC is generated.
    assert!(
        committed(&outputs.pac) == rendered.pac,
        "{} is not the rendered PAC: run `cargo registers generate --chip esp32s31`",
        outputs.pac.display()
    );
    assert!(
        committed(&outputs.linker) == rendered.linker,
        "{} is not the rendered fragment: run `cargo registers generate --chip esp32s31`",
        outputs.linker.display()
    );
}
