//! `cargo fw idf`: list and build the catalog of tracked ESP-IDF firmware
//! ([`oer_build_image_build::esp_idf::catalog`], which builds it).

use std::path::Path;

use oer_build_image_build::Result;
use oer_build_image_build::esp_idf::catalog::{self, entries, entry};
use oer_build_image_esp_idf as idf;

/// `cargo fw idf list`: image, chip, project and last build.
pub fn list(root: &Path) -> Result<()> {
    for entry in entries(&oer_host_os_files::Host, root)? {
        let built = std::fs::read(idf::output(root, &entry.project(root)).join("build.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<idf::Build>(&bytes).ok())
            .map_or_else(
                || String::from("not built"),
                |build| format!("built {}", &build.application_sha256[..12]),
            );
        let held = entry
            .hold
            .as_deref()
            .map_or_else(String::new, |reason| format!(" HELD: {reason}"));
        println!(
            "{:<24} {:<10} {:<48} {built}{held}",
            entry.image,
            entry.chip,
            entry.directory.display()
        );
    }
    Ok(())
}

/// Refuse `seed` for an image of the catalog, whose build has none; any other image passes.
pub fn refuse_seed(
    fs: &dyn oer_host_os_files::FileSystem,
    root: &Path,
    image: &str,
    seed: std::num::NonZeroU32,
) -> Result<()> {
    if entries(fs, root)?.iter().any(|entry| entry.image == image) {
        return Err(format!(
            "`{image}` is an ESP-IDF image of the catalog, which no layout seed shuffles: \
             flash it without `--layout-seed {seed}`"
        )
        .into());
    }
    Ok(())
}

/// `cargo fw idf build IMAGE`: build against the pinned ESP-IDF and print
/// the image, its digest and its file.
pub fn build(parent: oer_host_os_process::Parent, root: &Path, image: &str) -> Result<()> {
    let entries = entries(&oer_host_os_files::Host, root)?;
    let entry = entry(&entries, image)?;
    let build = catalog::build(parent, root, image)?;
    let (path, digest) = catalog::product(&build);
    println!("{:<24} {digest} {}", entry.image, path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_is_refused_for_an_image_of_the_catalog_alone() {
        let root = Path::new("/repository");
        let fs = oer_host_os_files::Memory::new();
        fs.put(
            &root.join("lab/peers/esp32c5-wifi-injector/firmware.toml"),
            include_bytes!("../../../lab/peers/esp32c5-wifi-injector/firmware.toml"),
        )
        .unwrap();
        let entries = entries(&fs, root).unwrap();
        let image = &entries.first().unwrap().image;
        let seed = std::num::NonZeroU32::new(7).unwrap();
        let refused = refuse_seed(&fs, root, image, seed).unwrap_err().to_string();
        assert!(
            refused.contains("which no layout seed shuffles"),
            "{refused}"
        );
        refuse_seed(&fs, root, "esp32s31-hart-1", seed).unwrap();
    }
}
