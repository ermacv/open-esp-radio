//! The chips with a vendor verification project and its fixed layout.
//!
//! The supported chips are those with a profile
//! ([`oer_tools_chip_profile::Profile`]); a chip has a vendor verification project
//! when its pins `chips/<chip>/vendor/artifacts.toml` also exist. Its verification
//! files live at fixed paths below that directory, so no task keeps its own
//! list of chips.
use crate::artifacts::Result;
use oer_tools_os_durable::{FileSystem, Host};
use std::path::Path;

/// Directory of every chip, relative to the root.
const CHIPS: &str = "chips";

/// Every supported chip, sorted: the chips with a profile.
pub fn supported(root: &Path) -> Result<Vec<String>> {
    oer_tools_chip_profile::supported(&Host, root)
}

/// Every supported chip with a vendor verification project, sorted: those
/// whose pins exist.
pub fn projects(root: &Path) -> Result<Vec<String>> {
    projects_in(&Host, root)
}

/// [`projects`] in `fs`.
fn projects_in(fs: &dyn FileSystem, root: &Path) -> Result<Vec<String>> {
    Ok(oer_tools_chip_profile::supported(fs, root)?
        .into_iter()
        .filter(|chip| Project::new_in(fs, root, chip).is_ok())
        .collect())
}

/// The vendor verification project of one supported chip.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Project(String);

impl Project {
    /// `name`, when it is supported and has a verification project;
    /// otherwise an error that lists the supported chips or names the
    /// missing project.
    pub fn new(root: &Path, name: &str) -> Result<Self> {
        Self::new_in(&Host, root, name)
    }

    /// [`Project::new`] in `fs`.
    fn new_in(fs: &dyn FileSystem, root: &Path, name: &str) -> Result<Self> {
        let id = oer_tools_chip_profile::Profile::load(fs, root, name)?
            .facts
            .id;
        crate::manifest_path_in(fs, root, &id)?;
        Ok(Self(id))
    }

    pub fn name(&self) -> &str {
        &self.0
    }

    /// The single pin of the chip's vendor artifacts.
    pub fn artifacts(&self) -> String {
        crate::manifest(&self.0)
    }

    /// The chip's ROM as its profile's `[rom]` names it: the pinned ROM
    /// ELF's artifact id and the reviewed summaries of the ROM functions its
    /// images call, relative to the root; `None` for a chip without one.
    pub fn rom(&self, root: &Path) -> Result<Option<oer_chips_family_facts::Rom>> {
        Ok(oer_tools_chip_profile::Profile::load(&Host, root, &self.0)?
            .facts
            .rom)
    }

    /// The chip's registry of reviewed vendor-function fingerprints.
    pub fn provenance_registry(&self) -> String {
        format!("{CHIPS}/{}/vendor/facts/provenance.toml", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracked_chips_are_supported_and_others_are_rejected_with_the_list() {
        let fs = crate::artifacts::repository();
        let root = Path::new(crate::artifacts::ROOT);
        let supported = oer_tools_chip_profile::supported(&fs, root).unwrap();
        assert!(supported.contains(&"esp32s31".to_owned()), "{supported:?}");
        let error = Project::new_in(&fs, root, "chip-x")
            .unwrap_err()
            .to_string();
        assert!(error.contains("unsupported chip `chip-x`"), "{error}");
        assert!(error.contains(&supported.join(", ")), "{error}");
        assert_eq!(
            Project::new_in(&fs, root, "esp32s31").unwrap().name(),
            "esp32s31"
        );
    }

    #[test]
    fn the_projects_are_the_chips_with_pins() {
        let fs = crate::artifacts::repository();
        let root = Path::new(crate::artifacts::ROOT);
        let projects = projects_in(&fs, root).unwrap();
        assert_eq!(projects, ["esp32s31"]);
        // A supported chip without its pins has no project.
        fs.remove_file(&root.join(crate::manifest("esp32s31")))
            .unwrap();
        assert!(projects_in(&fs, root).unwrap().is_empty());
        let error = Project::new_in(&fs, root, "esp32s31")
            .unwrap_err()
            .to_string();
        assert!(error.contains("esp32c5"), "{error}");
    }

    #[test]
    fn paths_follow_the_chip_directory() {
        for name in ["esp32c5", "esp32s31"] {
            let chip = Project(name.to_owned());
            assert_eq!(
                chip.artifacts(),
                format!("chips/{name}/vendor/artifacts.toml")
            );
            assert_eq!(
                chip.provenance_registry(),
                format!("chips/{name}/vendor/facts/provenance.toml")
            );
        }
    }
}
