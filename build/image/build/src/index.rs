//! The page to begin with, `target/fw/index.html`, over the images that lie below it.

use std::path::{Path, PathBuf};

use oer_build_image_report::index::{self, Built, Level};
use oer_host_os_files::{FileSystem, Kind};

use crate::Result;

/// The images of `directory`, whose pages lie at `prefix` from the page's place, by their names.
fn built(fs: &dyn FileSystem, directory: &Path, prefix: &str) -> Result<Vec<Built>> {
    if fs.kind(directory)? != Some(Kind::Directory) {
        return Ok(Vec::new());
    }
    let mut images = Vec::new();
    for name in fs.read_dir(directory)? {
        let place = directory.join(&name);
        let Some(image) = name.to_str() else {
            continue;
        };
        // What lies beside the images: these pages, a compile cache, a build that made no record.
        if fs.kind(&place)? != Some(Kind::Directory) {
            continue;
        }
        let record = place.join(crate::sizes::FILE);
        if fs.kind(&record)? != Some(Kind::File) {
            continue;
        }
        images.push(Built {
            image: image.to_owned(),
            directory: format!("{prefix}{image}"),
            record: index::summary(&fs.read(&record)?),
        });
    }
    images.sort_by(|a, b| a.image.cmp(&b.image));
    Ok(images)
}

/// Write the page of the images that lie below `root`'s `target/fw`, and of the passes where their page
/// lies there; the page's path.
///
/// # Errors
///
/// A directory or a record there does not read, or the page is not written.
pub fn write(fs: &dyn FileSystem, root: &Path) -> Result<PathBuf> {
    let directory = root.join("target/fw");
    let mut levels = Vec::new();
    for level in [crate::Level::Size, crate::Level::Speed] {
        let (below, prefix) = match level {
            crate::Level::Size => (directory.clone(), String::new()),
            crate::Level::Speed => (directory.join(level.name()), format!("{}/", level.name())),
        };
        levels.push(Level {
            name: level.name().to_owned(),
            images: built(fs, &below, &prefix)?,
        });
    }
    let mut beside = Vec::new();
    for page in index::Beside::ALL {
        if fs.kind(&directory.join(page.file()))? == Some(Kind::File) {
            beside.push(page);
        }
    }
    let page = directory.join(index::FILE);
    crate::write_over(fs, &page, index::render(&levels, &beside).as_bytes())?;
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_host_os_files::Memory;

    #[test]
    fn the_page_has_every_directory_with_a_record_at_both_levels() {
        let fs = Memory::new();
        let root = Path::new("/w");
        for record in ["station", "aes", "speed/station"] {
            fs.put(
                &root.join("target/fw").join(record).join("report.json"),
                b"{}",
            )
            .unwrap();
        }
        fs.put(&root.join("target/fw/cargo/kept"), b"").unwrap();
        let page = write(&fs, root).unwrap();
        assert_eq!(page, root.join("target/fw/index.html"));
        let read = || String::from_utf8(fs.read(&page).unwrap()).unwrap();
        let text = read();
        let places: Vec<_> = [
            "href=\"aes/report.html\"",
            "href=\"station/report.html\"",
            "href=\"speed/station/report.html\"",
        ]
        .iter()
        .map(|link| text.find(link).unwrap_or_else(|| panic!("{link}\n{text}")))
        .collect();
        assert!(places.is_sorted());
        assert!(!text.contains("cargo") && !text.contains("passes.html"));
        fs.put(&root.join("target/fw/passes.html"), b"").unwrap();
        write(&fs, root).unwrap();
        assert!(read().contains("href=\"passes.html\""));
    }
}
