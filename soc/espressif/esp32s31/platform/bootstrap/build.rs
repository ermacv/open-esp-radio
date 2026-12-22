#![expect(
    clippy::disallowed_macros,
    clippy::expect_used,
    reason = "the rows no step rewrites"
)]
fn main() {
    let (facts, files) = oer_tools_chip_facts::tracked::facts("esp32s31").expect("S31 facts");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../..");
    for file in files {
        println!("cargo:rerun-if-changed={}", root.join(file).display());
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    std::fs::write(
        out.join("lp-fast-source.rs"),
        oer_tools_chip_render::lp_fast_source(&facts).expect("the LP-fast source"),
    )
    .expect("write the LP-fast source from the chip facts");
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("riscv32") {
        return;
    }
    println!("cargo:rerun-if-env-changed=PSRAM_RUNTIME_BIN");
    assert!(
        std::env::var_os("PSRAM_RUNTIME_BIN").is_some(),
        "PSRAM_RUNTIME_BIN must name the packed stage-two runtime"
    );
    std::fs::write(
        out.join("flash-capacity.rs"),
        oer_tools_chip_render::flash_capacity(&facts).expect("the module's flash capacity"),
    )
    .expect("write flash capacity from module facts");
    let (offset, table) =
        oer_tools_chip_render::flash_image(&facts).expect("the image's flash offset");
    println!("cargo:rerun-if-changed={}", root.join(table).display());
    std::fs::write(out.join("flash-image.rs"), offset)
        .expect("write the image's flash offset from the partition table");
    oer_tools_chip_render::link::configure_bootstrap(
        "esp32s31",
        "oer-soc-espressif-esp32s31-platform-bootstrap",
    )
    .expect("link the bootstrap with the shared scripts");
}
