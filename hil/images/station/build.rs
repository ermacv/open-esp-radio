//! Renders the longest chain that the image's radio sends, by which the socket of the library is as long as it is.

use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!(
        "cargo:rerun-if-env-changed={}",
        oer_build_image_radio::VARIABLE
    );
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    let handed = std::env::var(oer_build_image_radio::VARIABLE).ok();
    let chain = oer_build_image_radio::longest_chain(handed.as_deref())?;
    std::fs::write(
        out.join("chain.rs"),
        format!(
            "/// The longest chain that the image's radio sends.\nconst CHAIN: usize = {chain};\n"
        ),
    )?;
    Ok(())
}
