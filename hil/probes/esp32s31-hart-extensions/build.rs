fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("riscv32") {
        oer_build_chip_render::link::configure_runtime(
            "esp32s31",
            "oer-hil-probes-esp32s31-hart-extensions",
        )?;
    }
    Ok(())
}
