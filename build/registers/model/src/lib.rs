//! The register model of a chip: block types, the chip root, memory
//! layouts and the ownership policy (`chip_model`, `chip_policy`), the thin
//! PAC renderer over them (`chip_render`) and the evidence catalogs every
//! fact cites.
#![expect(
    clippy::allow_attributes,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::use_debug,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::match_wildcard_for_single_variants,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![cfg_attr(
    test,
    expect(
        clippy::unwrap_in_result,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::let_underscore_must_use,
    reason = "host tool: the rule covers the code an image reaches"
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
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "host tool: the ban covers the code an image reaches"
)]

use std::{
    ops::Range,
    path::{Component, Path, PathBuf},
};

use oer_tools_os_durable::FileSystem;

mod agreement;
pub mod analog;
pub mod chip_model;
pub mod chip_policy;
pub mod chip_render;
mod descriptions;
mod layouts;
mod register_evidence;
mod review_defaults;
#[cfg(any(test, feature = "test-support"))]
pub mod synthetic;

pub use descriptions::descriptions;
pub use layouts::{
    LayoutAccess, LayoutArray, LayoutField, LayoutKind, LayoutPhase, LayoutUnit, LayoutWriter,
    MemoryLayout, PointerEncoding,
};
pub use register_evidence::{RegisterEvidenceCatalog, RegisterEvidenceRange, RegisterEvidenceSet};
pub use review_defaults::ReviewMetadata;

/// One chip's register model as the repository holds it:
/// `soc/<vendor>/<soc>/registers/` with its root `chip.toml`, the block types and
/// layouts it includes, every evidence catalog of `evidence/` and the
/// ownership policy `policy.toml`.
pub struct Chip {
    /// `soc/<vendor>/<soc>/registers` below the checkout.
    pub directory: PathBuf,
    pub evidence: RegisterEvidenceSet,
    pub model: chip_model::ChipModel,
    /// What the model is read from: its directory, and the facts of each
    /// unit and device it takes.
    pub inputs: Vec<PathBuf>,
}

/// Why a chip's register model did not load.
#[derive(Debug, thiserror::Error)]
pub enum ChipError {
    #[error(transparent)]
    Evidence(#[from] Error),
    #[error(transparent)]
    Model(#[from] chip_model::Error),
    #[error(transparent)]
    Policy(#[from] chip_policy::Error),
    /// The chip's facts do not load or give no geometry.
    #[error("the chip's facts: {0}")]
    Facts(String),
    /// A device the chip's facts name does not load: the shape refused
    /// its type or its sources.
    #[error("a device the chip's facts name: {0}")]
    Device(#[from] oer_build_registers_shape::Error),
    /// The model loads and its PAC does not render.
    #[error("the PAC: {0}")]
    Render(oer_build_registers_shape::Error),
    #[error("{path}: {source}", path = path.display())]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl Chip {
    /// The register directory of `chip` below the checkout `root`.
    pub fn directory(root: &Path, chip: &str) -> PathBuf {
        root.join("soc/espressif").join(chip).join("registers")
    }

    /// Load `chip`'s root and every evidence catalog below the checkout
    /// `root` in `fs`.
    pub fn load(
        fs: &dyn FileSystem,
        root: &Path,
        chip: &str,
    ) -> std::result::Result<Self, ChipError> {
        let directory = Self::directory(root, chip);
        let evidence = directory.join("evidence");
        let mut catalogs = Vec::new();
        for name in fs.read_dir(&evidence).map_err(Error::from)? {
            let path = evidence.join(name);
            if path
                .extension()
                .is_some_and(|extension| extension == "toml")
            {
                catalogs.push(path);
            }
        }
        catalogs.sort();
        let evidence = RegisterEvidenceSet::load_all(fs, &catalogs)?;
        let (facts, chip_facts) = facts(fs, root, chip)?;
        let model =
            chip_model::ChipModel::load(fs, root, &directory.join("chip.toml"), &evidence, &facts)?;
        if let Some(facts) = &chip_facts {
            agreement::agrees_with_facts(&model, facts).map_err(ChipError::Facts)?;
        }
        let units = model
            .units()
            .values()
            .map(|placed| placed.directory.as_str());
        let devices = chip_facts.iter().flat_map(|facts| facts.device_units());
        let inputs = core::iter::once(directory.clone())
            .chain(
                units
                    .chain(devices)
                    .map(|unit| root.join(unit).join("facts")),
            )
            .collect();
        Ok(Self {
            directory,
            evidence,
            model,
            inputs,
        })
    }

    /// The PAC as its crate compiles it: every rule of the policy, read in
    /// `fs`, checked.
    ///
    /// # Errors
    ///
    /// The policy is refused, or a record of it renders nothing.
    pub fn pac(&self, fs: &dyn FileSystem) -> std::result::Result<String, ChipError> {
        chip_render::render(&self.model, &self.policy(fs)?).map_err(ChipError::Render)
    }

    /// The ownership policy `policy.toml` over the root, in `fs`.
    pub fn policy(
        &self,
        fs: &dyn FileSystem,
    ) -> std::result::Result<chip_policy::ChipPolicy, ChipError> {
        Ok(chip_policy::ChipPolicy::load(
            fs,
            &self.directory.join("policy.toml"),
            &self.model,
            &self.evidence,
        )?)
    }
}

/// The PAC crate's recipe: `chip`'s PAC, read from the host's file system
/// below the checkout `root`, written to `out/pac.rs`; the files and
/// directories it comes from, for the recipe to track. The chip's facts are
/// compiled into this crate, so a change of one builds the recipe anew.
///
/// # Errors
///
/// The model or the policy is refused, a record of the policy renders
/// nothing, or the file is not written.
pub fn render_into(
    root: &Path,
    chip: &str,
    out: &Path,
) -> std::result::Result<Vec<PathBuf>, ChipError> {
    let chip = Chip::load(&oer_tools_os_durable::Host, root, chip)?;
    let path = out.join("pac.rs");
    std::fs::write(&path, chip.pac(&oer_tools_os_durable::Host)?)
        .map_err(|source| ChipError::Write { path, source })?;
    Ok(chip.inputs)
}

/// What the model takes from the facts of `chip` below `root` in `fs`
/// (`oer-build-chip-facts`, resolved through its layers), and those facts;
/// the default and none for a chip without facts.
fn facts(
    fs: &dyn FileSystem,
    root: &Path,
    chip: &str,
) -> std::result::Result<(chip_model::Facts, Option<oer_build_chip_facts::Facts>), ChipError> {
    let supported = oer_build_chip_profile::supported(fs, root)
        .map_err(|error| ChipError::Facts(error.to_string()))?;
    if !supported.iter().any(|id| id == chip) {
        return Ok((chip_model::Facts::default(), None));
    }
    let facts = oer_build_chip_profile::Profile::load(fs, root, chip)
        .map_err(|error| ChipError::Facts(error.to_string()))?
        .facts;
    let mut model = model_facts(&facts).map_err(ChipError::Facts)?;
    // Each device's unit: its directory, below the checkout, read by the
    // shape alone.
    for device in facts.devices() {
        let oer_build_chip_facts::Attach::CommandPort(attach) = &device.attach;
        let unit = oer_build_registers_shape::device::Device::load(fs, &root.join(&device.device))?;
        model.devices.push(chip_model::FactsDevice {
            port: attach.port.clone(),
            unit,
        });
    }
    Ok((model, Some(facts)))
}

/// What the model takes from `facts` alone: the geometry of its
/// `[interrupts]`, none without it, and every place of its memory map with
/// attributes. The devices the facts name are read from their directories
/// by the caller, which knows the checkout.
pub fn model_facts(
    facts: &oer_build_chip_facts::Facts,
) -> std::result::Result<chip_model::Facts, String> {
    let geometry = match &facts.interrupts {
        None => None,
        Some(interrupts) => {
            let harts = u32::try_from(interrupts.harts.len()).map_err(|error| error.to_string())?;
            Some(chip_model::Geometry::new(
                harts,
                interrupts.boot_hart,
                interrupts.lines,
                u32::from(interrupts.control_bits),
            )?)
        }
    };
    let memory = facts.memory.as_ref().map_or_else(Vec::new, |memory| {
        let places = core::iter::once(oer_build_chip_facts::MemoryPlace::InternalSram).chain(
            memory
                .regions()
                .into_iter()
                .map(|mapped| oer_build_chip_facts::MemoryPlace::Mapped(mapped.name)),
        );
        places
            .filter_map(|place| {
                let (region, attributes) = memory.place(place)?;
                Some(chip_model::FactsMemory {
                    place,
                    base: u64::from(region.origin()),
                    size: u64::from(region.length()),
                    kind: attributes.kind,
                })
            })
            .collect()
    });
    Ok(chip_model::Facts {
        geometry,
        memory,
        devices: Vec::new(),
    })
}

/// The UTF-8 text of the file at `path` in `fs`: text that is not UTF-8
/// is the error `std::fs::read_to_string` gives, `InvalidData`.
pub(crate) fn read_text(fs: &dyn FileSystem, path: &Path) -> std::io::Result<String> {
    String::from_utf8(fs.read(path)?)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid register model: {0}")]
    Invalid(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Toml(#[from] toml_edit::TomlError),

    #[error(transparent)]
    TomlDeserialize(#[from] toml_edit::de::Error),

    #[error(transparent)]
    TomlSerialize(#[from] toml_edit::ser::Error),

    #[error("invalid {kind} {path}: {reason}")]
    Manifest {
        kind: &'static str,
        path: PathBuf,
        reason: String,
        span: Option<Range<usize>>,
    },
}

impl Error {
    fn message(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }

    fn manifest(kind: &'static str, path: &Path, error: impl std::fmt::Display) -> Self {
        Self::manifest_span(kind, path, error, None)
    }

    fn manifest_span(
        kind: &'static str,
        path: &Path,
        error: impl std::fmt::Display,
        span: Option<Range<usize>>,
    ) -> Self {
        Self::Manifest {
            kind,
            path: path.to_owned(),
            reason: error.to_string(),
            span,
        }
    }

    /// Returns source-neutral manifest diagnostic data for a presentation layer.
    pub fn manifest_diagnostic(&self) -> Option<(&'static str, &Path, &str, Option<Range<usize>>)> {
        match self {
            Self::Manifest {
                kind,
                path,
                reason,
                span,
            } => Some((*kind, path, reason, span.clone())),
            _ => None,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn mark_description(
    description: &mut Option<String>,
    naming: Option<&oer_build_registers_contracts::NameOrigin>,
) {
    use oer_build_registers_contracts::NameOrigin;

    let marker = match naming {
        Some(NameOrigin::Opaque) => "Opaque: meaning not established.",
        Some(NameOrigin::Descriptive) => "Project-assigned name.",
        Some(NameOrigin::Vendor) | None => return,
    };
    *description = Some(match description.take() {
        Some(text) if !text.trim().is_empty() => format!("{marker} {text}"),
        _ => marker.to_owned(),
    });
}

pub(crate) fn validate_relative_fragment(value: &str) -> Result<()> {
    let path = PathBuf::from(value);
    if path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(Error::message(format!(
            "register model fragment must be a safe relative path: {value:?}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_os_durable::Memory;

    #[test]
    fn a_model_file_is_utf8_text_and_other_bytes_are_invalid_data() {
        let fs = Memory::new();
        let (text, bytes) = (Path::new("/model/a.toml"), Path::new("/model/b.toml"));
        fs.put(text, "schema = 1\n".as_bytes()).unwrap();
        fs.put(bytes, &[0xff, 0xfe]).unwrap();
        assert_eq!(read_text(&fs, text).unwrap(), "schema = 1\n");
        assert_eq!(
            read_text(&fs, bytes).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        assert_eq!(
            read_text(&fs, Path::new("/model/missing.toml"))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::NotFound
        );
    }
}
