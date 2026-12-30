//! Renders the size of the bootstrap's words (`start-words.rs`, `oer_build_chip_render::sections`) into the build
//! directory, where the crate includes it.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    std::fs::write(
        out.join("start-words.rs"),
        oer_build_chip_render::sections::start_words(),
    )?;
    Ok(())
}
