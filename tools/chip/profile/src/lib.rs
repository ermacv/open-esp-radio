//! The chips this repository supports, from their tracked layered facts
//! (`oer-chips-family-facts`), and the stack policy of their image families
//! ([`policy`]).
//!
//! Every supported chip has `chips/<id>/facts/chip.toml`, its chip layer:
//! it extends the ISA of its harts and its family, and its module and board
//! extend it. A [`Profile`] is the resolved facts of the chip's board and the
//! image registry its chip layer holds (`[packages]`).
//! Everything else follows the id by convention
//! (`hil/probes/<id>-<name>`, `chips/<id>/registers`), and a capability exists
//! where its directory does.
//! Host tools resolve a chip through [`Profile::load`] instead of matching
//! chip names, so an unknown chip is refused with the supported ones.
//! Every reader of the repository's files takes the file system its caller
//! passes ([`FileSystem`]): `Host` in production, `Memory` in a test.
#![cfg_attr(
    test,
    expect(
        clippy::unwrap_in_result,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![cfg_attr(
    test,
    expect(
        clippy::cast_possible_truncation,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use oer_chips_family_facts::{Facts, Source};
use oer_tools_os_durable::{FileSystem, Kind};
use serde::{Deserialize, Serialize};

/// The root of the chip packages, whose `<id>/facts` directories hold
/// each chip's platform data.
const CHIPS: &str = "chips";

/// The platform data directory of chip `id` (`chips/<id>/facts`),
/// relative to the root: its layers, stack policy, partitions and ROM
/// function summaries.
pub fn platform_dir(id: &str) -> PathBuf {
    PathBuf::from(oer_chips_family_facts::platform_dir(id))
}

pub mod policy;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// One supported chip: its resolved facts and its image registry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Profile {
    /// The facts of the chip, its module and its board.
    pub facts: Facts,
    /// The chip's packages as the repository policies classify them.
    pub packages: Packages,
}

/// The image registry of a chip layer: the keys
/// [`oer_chips_family_facts::REGISTRY`] names.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    #[serde(default)]
    packages: Packages,
}

/// The `[packages]` table: the chip's packages by the role the repository
/// policies give them. Every list names root-workspace packages.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Packages {
    /// Generated register bindings: they state no crate-root unsafe policy
    /// and keep their own lint policy.
    #[serde(default)]
    pub generated: Vec<String>,
    /// The chip's closed radio PAC.
    #[serde(default)]
    pub closed_pac: Vec<String>,
    /// The only production consumers of the closed PACs.
    #[serde(default)]
    pub pac_consumers: Vec<String>,
    /// The chip's hardware backends the portable facade profiles must not
    /// reach.
    #[serde(default)]
    pub backends: Vec<String>,
    /// The chip's Wi-Fi packages.
    #[serde(default)]
    pub wifi: Vec<String>,
    /// The chip's Bluetooth packages.
    #[serde(default)]
    pub bluetooth: Vec<String>,
}

/// The repository's files in `fs`, every read recorded in the caller's
/// inputs.
struct Tree<'a> {
    fs: &'a dyn FileSystem,
    root: &'a Path,
    inputs: &'a mut oer_tools_os_durable::inputs::Inputs,
}

impl Source for Tree<'_> {
    fn read(&mut self, path: &str) -> oer_chips_family_facts::Result<String> {
        let path = self.root.join(path);
        self.inputs
            .read_to_string(self.fs, &path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()).into())
    }

    fn files(&mut self, directory: &str) -> oer_chips_family_facts::Result<Vec<String>> {
        let directory = self.root.join(directory);
        let entries = match self.fs.read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(format!("cannot list {}: {error}", directory.display()).into());
            }
        };
        Ok(entries
            .into_iter()
            .filter(|name| is_file(self.fs, &directory.join(name)))
            .map(|name| name.to_string_lossy().into_owned())
            .collect())
    }
}

/// Whether `path` names a file in `fs`, through a symbolic link: what
/// `Path::is_file` answers, so a path whose metadata cannot be read is no
/// file.
fn is_file(fs: &dyn FileSystem, path: &Path) -> bool {
    fs.metadata(path)
        .is_ok_and(|metadata| metadata.kind == Kind::File)
}

/// Bind each exact task range to the corresponding chip-policy default.
fn default_task_stack(source: &mut dyn Source, facts: &mut Facts) -> Result<()> {
    let Some(interrupts) = &facts.interrupts else {
        return Ok(());
    };
    let policy = format!(
        "{}/stack.toml",
        oer_chips_family_facts::platform_dir(&facts.id)
    );
    let text = source.read(&policy)?;
    let harts = u32::try_from(interrupts.harts.len())?;
    let defaults = oer_chips_family_facts::generate::default_task_stack_bytes(&text, harts)
        .map_err(|error| format!("{policy}: {error}"))?;
    let placement = facts
        .placement
        .as_mut()
        .ok_or("staged stacks need placement rules")?;
    for (&hart, bytes) in interrupts.harts.iter().zip(defaults) {
        let names = [
            format!("__runtime_cpu{hart}_task_stack_bottom"),
            format!("__runtime_cpu{hart}_task_stack_top"),
        ];
        let rule = placement
            .range
            .iter_mut()
            .find(|rule| rule.range == names)
            .ok_or("missing per-hart task stack placement rule")?;
        if rule.bytes.is_some() {
            return Err("task stack sizes belong to the chip stack policy".into());
        }
        rule.bytes = Some(u64::from(bytes));
    }
    Ok(())
}

impl Profile {
    /// The profile of `id` below `root` in `fs`, or an error naming the
    /// supported chips.
    pub fn load(fs: &dyn FileSystem, root: &Path, id: &str) -> Result<Self> {
        Self::load_with_inputs(
            fs,
            root,
            id,
            &mut oer_tools_os_durable::inputs::Inputs::default(),
        )
    }

    /// Load the profile and record every layer it reads in the caller's
    /// computation.
    pub fn load_with_inputs(
        fs: &dyn FileSystem,
        root: &Path,
        id: &str,
        inputs: &mut oer_tools_os_durable::inputs::Inputs,
    ) -> Result<Self> {
        if !supported(fs, root)?.iter().any(|chip| chip == id) {
            return Err(format!(
                "unsupported chip `{id}`; supported: {}",
                supported(fs, root)?.join(", ")
            )
            .into());
        }
        Self::from_source(&mut Tree { fs, root, inputs }, id)
    }

    /// The profile of `id` from the layer files this build compiled in
    /// ([`oer_chips_family_facts::tracked`]).
    pub fn tracked(id: &str) -> Result<Self> {
        Self::from_source(&mut oer_chips_family_facts::tracked::Tracked, id)
    }

    fn from_source(source: &mut dyn Source, id: &str) -> Result<Self> {
        let layers = oer_chips_family_facts::load(source, id)?;
        let top = layers.top().to_owned();
        let mut table = layers.table;
        let mut registry = toml::Table::new();
        for key in oer_chips_family_facts::REGISTRY {
            if let Some(value) = table.remove(*key) {
                registry.insert((*key).to_owned(), value);
            }
        }
        let registry: Registry = registry
            .try_into()
            .map_err(|error| format!("{top}: {error}"))?;
        let mut facts = Facts::from_table(id, &top, table)?;
        default_task_stack(source, &mut facts)?;
        Ok(Self {
            facts,
            packages: registry.packages,
        })
    }

    /// Every supported chip below `root` in `fs`, sorted by id.
    pub fn all(fs: &dyn FileSystem, root: &Path) -> Result<Vec<Self>> {
        supported(fs, root)?
            .iter()
            .map(|id| Self::load(fs, root, id))
            .collect()
    }

    /// `<root>/chips/<id>/<directory>`, such as `chips/<id>/vendor`.
    pub fn directory(&self, root: &Path, directory: &str) -> PathBuf {
        root.join(CHIPS).join(&self.facts.id).join(directory)
    }

    /// The bootstrap package the staged boot builds into every image beside
    /// its runtime.
    pub fn bootstrap_package(&self) -> String {
        format!("oer-chips-{}-platform-bootstrap", self.facts.id)
    }

    /// The chip's own stack policy (`chips/<id>/facts/stack.toml`), relative
    /// to the root: the move limit and reserves of every image of the chip.
    pub fn stack_policy(&self) -> PathBuf {
        platform_dir(&self.facts.id).join("stack.toml")
    }

    /// The input sections the chip's staged boot zeroes, comma separated,
    /// as the image linker reads them; empty for a chip without a staged
    /// boot.
    pub fn zeroed_inputs(&self) -> String {
        self.facts
            .staged
            .as_ref()
            .map(|staged| staged.zeroed_inputs.join(","))
            .unwrap_or_default()
    }
}

/// The Rust target of `id`'s firmware, from its facts.
pub fn rust_target(fs: &dyn FileSystem, root: &Path, id: &str) -> Result<String> {
    Ok(Profile::load(fs, root, id)?.facts.rust_target)
}

/// The family of every supported chip, keyed by chip id.
pub fn families(fs: &dyn FileSystem, root: &Path) -> Result<BTreeMap<String, String>> {
    Ok(Profile::all(fs, root)?
        .into_iter()
        .map(|profile| (profile.facts.id, profile.facts.family))
        .collect())
}

/// Ids of the chips with a chip layer below `root` in `fs`, sorted.
pub fn supported(fs: &dyn FileSystem, root: &Path) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for name in fs.read_dir(&root.join(CHIPS))? {
        let id = name.to_string_lossy().into_owned();
        if is_file(fs, &root.join(oer_chips_family_facts::chip_file(&id))) {
            ids.push(id);
        }
    }
    ids.sort();
    Ok(ids)
}

/// The parts of every chip directory the LAB service reads: its facts (the
/// family's layers among them) and its register model.
const SERVICE_PARTS: [&str; 2] = ["facts", "registers"];

/// The files below `root` the LAB service reads, relative to `root` and
/// sorted: every file of each `chips/<dir>/facts` and `chips/<dir>/registers`.
/// The service reads its chip profiles ([`Profile::load`], [`Profile::all`])
/// and the register models a reset cause names from them, so a copy of
/// exactly these files serves as its repository: `cargo stand` carries one
/// in each run of the service it publishes.
pub fn service_inputs(fs: &dyn FileSystem, root: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for chip in fs.read_dir(&root.join(CHIPS))? {
        for part in SERVICE_PARTS {
            walk(
                fs,
                root,
                &Path::new(CHIPS).join(&chip).join(part),
                &mut files,
            )?;
        }
    }
    files.sort();
    Ok(files)
}

/// Every file below `relative`, depth first; nothing when it is no
/// directory.
fn walk(fs: &dyn FileSystem, root: &Path, relative: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    if fs.kind(&root.join(relative))? != Some(Kind::Directory) {
        return Ok(());
    }
    for name in fs.read_dir(&root.join(relative))? {
        let child = relative.join(name);
        match fs.kind(&root.join(&child))? {
            Some(Kind::Directory) => walk(fs, root, &child, files)?,
            Some(Kind::File) => files.push(child),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_os_durable::Memory;

    /// The root of the repositories the tests hold in memory.
    const ROOT: &str = "/repository";

    /// A repository of the tracked layer files and partition tables.
    fn repository() -> Memory {
        let fs = Memory::new();
        let root = Path::new(ROOT);
        for (path, text) in oer_chips_family_facts::tracked::FILES
            .iter()
            .copied()
            .chain([(
                "chips/esp32s31/facts/partitions/applications.csv",
                include_str!("../../../../chips/esp32s31/facts/partitions/applications.csv"),
            )])
        {
            fs.put(&root.join(path), text.as_bytes()).unwrap();
        }
        fs
    }

    /// The text of `path` in `fs`.
    fn text(fs: &Memory, path: &Path) -> String {
        String::from_utf8(fs.read(path).unwrap()).unwrap()
    }

    #[test]
    fn the_service_s_inputs_hold_every_file_a_profile_reads() {
        let fs = repository();
        let root = Path::new(ROOT);
        fs.put(&root.join("chips/esp32s31/registers/chip.toml"), b"")
            .unwrap();
        fs.put(&root.join("chips/esp32s31/pac/src/lib.rs"), b"")
            .unwrap();
        let inputs = service_inputs(&fs, root).unwrap();
        assert!(inputs.contains(&PathBuf::from("chips/esp32s31/registers/chip.toml")));
        assert!(
            !inputs
                .iter()
                .any(|path| path.starts_with("chips/esp32s31/pac"))
        );
        let mut sorted = inputs.clone();
        sorted.sort();
        assert_eq!(inputs, sorted);
        for id in supported(&fs, root).unwrap() {
            let mut read = oer_tools_os_durable::inputs::Inputs::tracked();
            Profile::load_with_inputs(&fs, root, &id, &mut read).unwrap();
            for path in read.into_digests().into_keys() {
                let relative = path.strip_prefix(root).unwrap().to_owned();
                assert!(
                    inputs.contains(&relative),
                    "{} is read, not carried",
                    relative.display()
                );
            }
        }
    }

    #[test]
    fn the_tracked_profiles_load() {
        let fs = repository();
        let root = Path::new(ROOT);
        let chips = Profile::all(&fs, root).unwrap();
        assert!(!chips.is_empty());
        assert_eq!(families(&fs, root).unwrap().len(), chips.len());
        for chip in &chips {
            let facts = &chip.facts;
            assert_eq!(*chip, Profile::tracked(&facts.id).unwrap(), "{}", facts.id);
            assert!(
                oer_chips_family_facts::valid_identifier(&facts.family),
                "{}",
                facts.id
            );
            if let Some(flash) = &facts.flash {
                assert!(flash.bootloader < flash.partition_table, "{}", facts.id);
                assert!(flash.partition_table < flash.application, "{}", facts.id);
                // The partition table the platform defines exists.
                assert!(is_file(&fs, &root.join(&flash.partitions)), "{}", facts.id);
            }
            assert_eq!(
                chip.directory(root, "registers"),
                root.join("chips").join(&facts.id).join("registers")
            );
            if let Some(memory) = &facts.memory {
                assert!(memory.task_stack_region().is_some(), "{}", facts.id);
            }
            if let Some(placement) = &facts.placement {
                let memory = facts.memory.as_ref().unwrap();
                for rule in &placement.range {
                    assert!(memory.region(&rule.region).is_some(), "{}", facts.id);
                }
            }
        }
    }

    #[test]
    fn the_chip_stack_policy_sizes_the_default_task_stack() {
        let fs = repository();
        let root = Path::new(ROOT);
        let bytes = || -> Result<Option<u64>> {
            let placement = Profile::load(&fs, root, "esp32s31")?
                .facts
                .placement
                .expect("placement");
            Ok(placement
                .range
                .into_iter()
                .find(|rule| {
                    rule.range
                        == [
                            format!("__runtime_cpu{}_task_stack_bottom", 0),
                            format!("__runtime_cpu{}_task_stack_top", 0),
                        ]
                })
                .and_then(|rule| rule.bytes))
        };
        assert_eq!(bytes().unwrap(), Some(0x3_0000));
        let policy = root.join("chips/esp32s31/facts/stack.toml");
        let text = text(&fs, &policy);
        let key = "default_task_stack_bytes = { 0 = 0x30000, 1 = 0 }";
        assert!(text.contains(key));
        fs.put(
            &policy,
            text.replace(key, "default_task_stack_bytes = { 0 = 0x40000, 1 = 0 }")
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(bytes().unwrap(), Some(0x4_0000));
        fs.put(&policy, text.replace(key, "").as_bytes()).unwrap();
        assert!(bytes().is_err());
    }

    #[test]
    fn a_load_records_every_layer_it_reads() {
        let fs = repository();
        let root = Path::new(ROOT);
        let mut inputs = oer_tools_os_durable::inputs::Inputs::tracked();
        Profile::load_with_inputs(&fs, root, "esp32s31", &mut inputs).unwrap();
        let read: Vec<PathBuf> = inputs.into_digests().into_keys().collect();
        let mut expected: Vec<PathBuf> = [
            "chips/family/facts/layers/family.toml",
            "chips/esp32s31/facts/chip.toml",
            "chips/esp32s31/facts/rom-rev0.toml",
            "chips/esp32s31/facts/modules/esp32-s31-wroom.toml",
            "chips/esp32s31/facts/boards/esp32-s31-function-coreboard-1.toml",
            // The chip's stack policy sizes the default task stack.
            "chips/esp32s31/facts/stack.toml",
        ]
        .iter()
        .map(|path| root.join(path))
        .collect();
        expected.sort();
        assert_eq!(read, expected);
    }

    #[test]
    fn the_chip_states_no_guard_and_the_stack_policy_gives_each_hart_its_own() {
        let contract = Profile::tracked("esp32s31")
            .unwrap()
            .facts
            .interrupts
            .unwrap();
        assert!(contract.irq_stack_guard_bytes.is_empty());
        let policy: crate::policy::StackPolicy =
            toml::from_str(include_str!("../../../../chips/esp32s31/facts/stack.toml")).unwrap();
        policy.validate().unwrap();
        assert_eq!(
            policy.irq_stack_guard_bytes,
            BTreeMap::from([(0, 4096), (1, 1024)])
        );
    }

    #[test]
    fn a_chip_with_duplicate_harts_is_refused() {
        let fs = repository();
        let root = Path::new(ROOT);
        let path = root.join("chips/esp32s31/facts/chip.toml");
        let source = text(&fs, &path);
        assert!(source.contains("harts = [0, 1]"));
        fs.put(
            &path,
            source
                .replace("harts = [0, 1]", "harts = [0, 0]")
                .as_bytes(),
        )
        .unwrap();
        assert!(Profile::load(&fs, root, "esp32s31").is_err());
    }

    #[test]
    fn a_registry_key_outside_the_registry_is_refused() {
        let fs = repository();
        let root = Path::new(ROOT);
        let path = root.join("chips/esp32s31/facts/chip.toml");
        let source = text(&fs, &path);
        fs.put(
            &path,
            format!("{source}\n[packages]\nimage-names = []\n").as_bytes(),
        )
        .unwrap();
        let error = Profile::load(&fs, root, "esp32s31")
            .unwrap_err()
            .to_string();
        assert!(error.contains("image-names"), "{error}");
    }

    #[test]
    fn only_the_files_of_the_boards_directory_are_boards() {
        let fs = repository();
        let root = Path::new(ROOT);
        let boards = root.join(platform_dir("esp32s31")).join("boards");
        // A directory named like a board is none.
        fs.put(&boards.join("directory.toml").join("inner.toml"), b"")
            .unwrap();
        assert!(Profile::load(&fs, root, "esp32s31").is_ok());
        fs.put(&boards.join("other.toml"), b"").unwrap();
        let error = Profile::load(&fs, root, "esp32s31")
            .unwrap_err()
            .to_string();
        assert!(error.contains("has boards"), "{error}");
    }

    #[test]
    fn a_boards_directory_that_cannot_be_listed_is_an_error_and_an_absent_one_is_none() {
        use oer_tools_os_durable::{Errno, Fault, Operation};
        let fs = Memory::new();
        let root = Path::new(ROOT);
        fs.put(
            &root.join(platform_dir("esp32x9")).join("chip.toml"),
            standalone("esp32x9", "f").as_bytes(),
        )
        .unwrap();
        // No boards directory: the chip layer is the top.
        assert!(Profile::load(&fs, root, "esp32x9").is_ok());
        // The first listing is `supported`'s, the second the boards'.
        fs.fail_after(Operation::ReadDir, 1, Fault::Refuse(Errno::ACCESS));
        let error = Profile::load(&fs, root, "esp32x9").unwrap_err().to_string();
        assert!(error.contains("cannot list"), "{error}");
    }

    /// A chip layer without parents, module or board.
    fn standalone(id: &str, family: &str) -> String {
        format!(
            "schema = 2\nid = \"{id}\"\nfamily = \"{family}\"\nisa = \"rv32imac\"\nvendor-extensions = []\n\
             rust-target = \"riscv32imac-unknown-none-elf\"\nboot = \"staged\"\n\
             espflash-chip = \"x\"\nrevisions = []\nobserved-functions = []\n[properties]\nwifi-bands = []\n\
             bluetooth = []\nieee802154 = false\ncores = 1\n"
        )
    }

    #[test]
    fn an_unknown_chip_names_the_supported_ones() {
        let fs = Memory::new();
        let root = Path::new(ROOT);
        let platform = root.join(platform_dir("esp32x9"));
        fs.put(
            &platform.join("chip.toml"),
            standalone("esp32x9", "f").as_bytes(),
        )
        .unwrap();
        // A chip directory without a chip layer, and a file named like one.
        fs.put(
            &root.join(platform_dir("no-profile")).join("stack.toml"),
            b"",
        )
        .unwrap();
        fs.put(&root.join(CHIPS).join("README.md"), b"").unwrap();
        let error = Profile::load(&fs, root, "esp32s2").unwrap_err().to_string();
        assert_eq!(error, "unsupported chip `esp32s2`; supported: esp32x9");
        assert_eq!(supported(&fs, root).unwrap(), ["esp32x9"]);
        assert_eq!(
            Profile::load(&fs, root, "esp32x9").unwrap().facts.id,
            "esp32x9"
        );
    }

    #[test]
    fn supported_chips_are_sorted_and_a_tree_without_chips_is_refused() {
        let fs = Memory::new();
        let root = Path::new(ROOT);
        assert!(supported(&fs, root).is_err());
        for id in ["esp32x9", "esp32a1"] {
            fs.put(
                &root.join(platform_dir(id)).join("chip.toml"),
                standalone(id, "f").as_bytes(),
            )
            .unwrap();
        }
        assert_eq!(supported(&fs, root).unwrap(), ["esp32a1", "esp32x9"]);
    }

    #[test]
    fn a_profile_must_name_its_own_chip() {
        let fs = Memory::new();
        let root = Path::new(ROOT);
        fs.put(
            &root.join(platform_dir("esp32x9")).join("chip.toml"),
            standalone("other", "f").as_bytes(),
        )
        .unwrap();
        assert!(Profile::load(&fs, root, "esp32x9").is_err());
    }

    #[test]
    fn a_profile_must_name_a_valid_family() {
        let fs = Memory::new();
        let root = Path::new(ROOT);
        let chip = root.join(platform_dir("esp32x9")).join("chip.toml");
        fs.put(&chip, standalone("esp32x9", "espressif").as_bytes())
            .unwrap();
        assert_eq!(
            Profile::load(&fs, root, "esp32x9").unwrap().facts.family,
            "espressif"
        );
        fs.put(&chip, standalone("esp32x9", "Espressif").as_bytes())
            .unwrap();
        let error = Profile::load(&fs, root, "esp32x9").unwrap_err().to_string();
        assert!(error.contains("invalid family"), "{error}");
    }
}
