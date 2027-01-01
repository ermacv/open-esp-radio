//! Renders the longest chain that the image's radio sends, by which the socket behind it is as long as it is, and how many
//! clients its access point has places for, each a neighbor of the network. An image without a radio takes the library without its feature `radio`, and nothing is rendered.

#[cfg(feature = "radio")]
use std::path::PathBuf;

#[cfg(not(feature = "radio"))]
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}

#[cfg(feature = "radio")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!(
        "cargo:rerun-if-env-changed={}",
        oer_build_image_radio::VARIABLE
    );
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    let handed = std::env::var(oer_build_image_radio::VARIABLE).ok();
    let chain = oer_build_image_radio::longest_chain(handed.as_deref())?;
    let clients = oer_build_image_radio::clients(handed.as_deref())?;
    std::fs::write(
        out.join("chain.rs"),
        format!(
            "/// The longest chain that the image's radio sends.\nconst CHAIN: usize = {chain};\n\
             /// The places for the clients of its access point, if it has one.\n\
             const CLIENTS: Option<usize> = {clients:?};\n"
        ),
    )?;
    Ok(())
}
