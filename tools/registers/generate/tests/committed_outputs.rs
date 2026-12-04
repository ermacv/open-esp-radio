//! The committed outputs of every chip's register model, the PAC
//! (`chips/<chip>/pac/src/generated.rs`) and the DMA-window linker fragment
//! (`chips/<chip>/platform/layout/linker/dma-window.x`), are the ones the
//! generator renders from the model now: `cargo registers generate --check`,
//! run by the host tests.

use std::path::Path;

#[test]
fn the_committed_register_outputs_are_the_rendered_ones() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    oer_tools_registers_generate::generate(
        oer_tools_os_process::Parent::test_owner(),
        &root,
        "esp32s31",
        true,
    )
    .expect("the committed PAC and linker fragment are the rendered ones");
}
