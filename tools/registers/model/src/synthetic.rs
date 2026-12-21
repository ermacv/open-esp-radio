//! The renderer's synthetic chip (`chip_render/fixture/`): every field
//! class, register construct and ownership flag, held in a file system in
//! memory and edited per case. The model's tests and the rendered variants
//! of `oer-tools-registers-model-rendered` load it from here.

use std::path::{Path, PathBuf};

use oer_tools_os_durable::Memory;

use crate::{
    RegisterEvidenceSet,
    chip_model::{ChipModel, Facts, FactsDevice, FactsMemory, Geometry},
    chip_policy::ChipPolicy,
};

/// Where the synthetic chip's file system holds it.
pub const DIR: &str = "/fixture";

/// The synthetic chip's files, by their paths below [`DIR`].
const FIXTURE: [(&str, &str); 8] = [
    (
        "evidence.toml",
        include_str!("chip_render/fixture/evidence.toml"),
    ),
    ("chip.toml", include_str!("chip_render/fixture/chip.toml")),
    (
        "platform.toml",
        include_str!("chip_render/fixture/platform.toml"),
    ),
    (
        "policy.toml",
        include_str!("chip_render/fixture/policy.toml"),
    ),
    (
        "types/radio.toml",
        include_str!("chip_render/fixture/types/radio.toml"),
    ),
    (
        "types/etm.toml",
        include_str!("chip_render/fixture/types/etm.toml"),
    ),
    (
        "types/counter.toml",
        include_str!("chip_render/fixture/types/counter.toml"),
    ),
    (
        "layouts/rx-descriptor.toml",
        include_str!("chip_render/fixture/layouts/rx-descriptor.toml"),
    ),
];

/// Why an edited synthetic chip does not render.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// An edit's file does not hold the text it replaces.
    #[error("{path} holds no {from:?}")]
    Edit { path: String, from: String },
    /// The file system in memory refused a file.
    #[error("{path}: {source}", path = path.display())]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(transparent)]
    Evidence(#[from] crate::Error),
    #[error(transparent)]
    Model(#[from] crate::chip_model::Error),
    #[error(transparent)]
    Policy(#[from] crate::chip_policy::Error),
    #[error(transparent)]
    Render(#[from] crate::chip_render::Error),
    /// The fixture's facts file states no geometry.
    #[error("{path}: {reason}", path = path.display())]
    Facts { path: PathBuf, reason: String },
}

/// The facts a fixture states in its file `path` in `fs`, as the chip's
/// facts give them to the model: `[interrupts]` `harts` (the list 0 to
/// n - 1), `boot-hart`, `lines` and `control-bits`, the places of its
/// memory map (`[[memory]]` `place`, `base`, `size`, `kind`) and the
/// devices attached to command ports (`[[devices]]` `port` and `unit`, its
/// directory in `fs`, read by the shape). A chip without facts without the
/// file.
pub fn facts_at(fs: &dyn oer_tools_os_durable::FileSystem, path: &Path) -> Result<Facts, Error> {
    let fail = |reason: String| Error::Facts {
        path: path.to_owned(),
        reason,
    };
    if fs
        .kind(path)
        .map_err(|error| fail(error.to_string()))?
        .is_none()
    {
        return Ok(Facts::default());
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        interrupts: Option<Interrupts>,
        #[serde(default)]
        memory: Vec<Place>,
        #[serde(default)]
        devices: Vec<Device>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "kebab-case", deny_unknown_fields)]
    struct Device {
        port: String,
        unit: Option<String>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "kebab-case", deny_unknown_fields)]
    struct Interrupts {
        harts: Vec<u32>,
        boot_hart: u32,
        lines: u32,
        control_bits: u32,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "kebab-case", deny_unknown_fields)]
    struct Place {
        place: oer_tools_chip_facts::MemoryPlace,
        base: u64,
        size: u64,
        kind: oer_tools_chip_facts::RegionKind,
    }
    let text = crate::read_text(fs, path).map_err(|error| fail(error.to_string()))?;
    let file: File = toml_edit::de::from_str(&text).map_err(|error| fail(error.to_string()))?;
    let geometry = match file.interrupts {
        None => None,
        Some(interrupts) => {
            let harts =
                u32::try_from(interrupts.harts.len()).map_err(|error| fail(error.to_string()))?;
            if !interrupts.harts.iter().copied().eq(0..harts) {
                return Err(fail("the harts are the list 0 to n - 1".into()));
            }
            Some(
                Geometry::new(
                    harts,
                    interrupts.boot_hart,
                    interrupts.lines,
                    interrupts.control_bits,
                )
                .map_err(fail)?,
            )
        }
    };
    Ok(Facts {
        geometry,
        memory: file
            .memory
            .into_iter()
            .map(|place| FactsMemory {
                place: place.place,
                base: place.base,
                size: place.size,
                kind: place.kind,
            })
            .collect(),
        devices: file
            .devices
            .into_iter()
            .map(|device| {
                Ok(FactsDevice {
                    unit: device
                        .unit
                        .map(|unit| {
                            oer_tools_registers_shape::device::Device::load(fs, Path::new(&unit))
                        })
                        .transpose()
                        .map_err(|error| fail(error.to_string()))?,
                    port: device.port,
                })
            })
            .collect::<Result<_, Error>>()?,
    })
}

/// The synthetic chip's file `relative` in its file system.
pub fn at(relative: &str) -> PathBuf {
    Path::new(DIR).join(relative)
}

/// The synthetic chip in its own file system at [`DIR`], each edit
/// `(path, from, to)` applied once to the file `path`; an edit of a file
/// the chip lacks, from nothing, writes it.
pub fn edited<P, F, T>(edits: &[(P, F, T)]) -> Result<Memory, Error>
where
    P: AsRef<str>,
    F: AsRef<str>,
    T: AsRef<str>,
{
    let fs = Memory::new();
    let put = |relative: &str, text: &str| {
        let path = at(relative);
        fs.put(&path, text.as_bytes())
            .map_err(|source| Error::Write { path, source })
    };
    for (relative, text) in FIXTURE {
        let mut text = text.to_owned();
        for (path, from, to) in edits.iter().filter(|(path, ..)| path.as_ref() == relative) {
            let (path, from) = (path.as_ref(), from.as_ref());
            if !text.contains(from) {
                return Err(Error::Edit {
                    path: path.to_owned(),
                    from: from.to_owned(),
                });
            }
            text = text.replacen(from, to.as_ref(), 1);
        }
        put(relative, &text)?;
    }
    for (path, _, text) in edits.iter().filter(|(path, from, _)| {
        from.as_ref().is_empty() && FIXTURE.iter().all(|(file, _)| *file != path.as_ref())
    }) {
        put(path.as_ref(), text.as_ref())?;
    }
    Ok(fs)
}

/// The synthetic chip in `fs`, loaded: its model and its policy.
pub fn load(fs: &Memory) -> Result<(ChipModel, ChipPolicy), Error> {
    let evidence = RegisterEvidenceSet::load_all(fs, &[at("evidence.toml")])?;
    let facts = facts_at(fs, &at("platform.toml"))?;
    let model = ChipModel::load(fs, &at("chip.toml"), &evidence, &facts)?;
    let policy = ChipPolicy::load(fs, &at("policy.toml"), &model, &evidence)?;
    Ok((model, policy))
}

/// The rendering of the synthetic chip with `edits`.
pub fn render<P, F, T>(edits: &[(P, F, T)]) -> Result<String, Error>
where
    P: AsRef<str>,
    F: AsRef<str>,
    T: AsRef<str>,
{
    let (model, policy) = load(&edited(edits)?)?;
    Ok(crate::chip_render::render(&model, &policy)?)
}

/// The `[interrupts]` of the facts file (`platform.toml`, [`facts_at`]) of
/// `harts` harts booting on hart 0, with a CLIC of 48 lines and 3 control
/// bits: an edit from nothing writes it before the fixture's memory.
pub fn platform(harts: u32) -> String {
    format!(
        "[interrupts]\nboot-hart = 0\nharts = {:?}\nlines = 48\ncontrol-bits = 3\n",
        (0..harts).collect::<Vec<_>>()
    )
}

/// The edits that give the synthetic chip `harts` harts (its
/// `platform.toml`) and make the instances `local` hart-local.
pub fn hart_local(harts: u32, local: &[&str]) -> Vec<(&'static str, String, String)> {
    let mut edits = vec![("platform.toml", String::new(), platform(harts))];
    edits.extend(local.iter().map(|instance| {
        (
            "chip.toml",
            format!("name = \"{instance}\"\n"),
            format!("name = \"{instance}\"\nhart-local = {{ sources = [\"SRC_HEADER\"] }}\n"),
        )
    }));
    edits
}

/// Radio 0 hart-local on two harts, its two `RAD_HALF%s` bytes held by a
/// shared part with a hart's proof (`Pending`, its stores `pend` and
/// `unpend`), which radio 0's task observes.
pub fn pending_bytes() -> Vec<(&'static str, String, String)> {
    let mut edits = hart_local(2, &["RADIO0"]);
    edits.extend(
        [
            (
                "types/radio.toml",
                "width = 16\ndim = { count = 2, stride = 2 }",
                "width = 8\ndim = { count = 2, stride = 1 }",
            ),
            (
                "types/radio.toml",
                "name = \"V\"\nbits = \"15:0\"",
                "name = \"V\"\nbits = \"7:0\"",
            ),
            (
                "policy.toml",
                "registers = [\"RAD_HALF%s\", \"RAD_CH0.CNT\"]",
                "registers = [\"RAD_CH0.CNT\"]",
            ),
            (
                "policy.toml",
                "\"RAD_CH%s.CONF\", \"RAD_CH1.CNT\"]",
                "\"RAD_CH%s.CONF\", \"RAD_CH1.CNT\"]\nobserves = [\"RAD_HALF%s\"]\ndescription = \"The task reads the pending bytes.\"\nsources = [\"SRC_DRIVER\"]",
            ),
            (
                "policy.toml",
                "[[partitions]]\nname = \"SecondPeripherals\"",
                "[[partitions]]\nname = \"PendingPeripherals\"\nmember = \"pending\"\ndescription = \"Radio 0's pending bytes.\"\n\n\
                 [[partitions.parts]]\nname = \"Pending\"\ninstance = \"RADIO0\"\nregisters = [\"RAD_HALF%s\"]\nshared = true\n\
                 hart-proof = \"oer_portable_riscv::OnHart\"\ndescription = \"The pending bytes every context stores on its own hart.\"\nsources = [\"SRC_DRIVER\"]\n\n\
                 [[partitions]]\nname = \"SecondPeripherals\"",
            ),
            (
                "policy.toml",
                "chip = \"testchip\"\n",
                "chip = \"testchip\"\n\n\
                 [[fixed-register-images]]\nname = \"pend\"\nregister = \"RADIO0.RAD_HALF%s\"\nvalue = 0x01\nwhole-word = true\nsources = [\"SRC_DRIVER\"]\n\n\
                 [[fixed-register-images]]\nname = \"unpend\"\nregister = \"RADIO0.RAD_HALF%s\"\nvalue = 0x00\nwhole-word = true\nsources = [\"SRC_DRIVER\"]\n",
            ),
        ]
        .map(|(path, from, to)| (path, from.to_owned(), to.to_owned())),
    );
    edits
}

#[cfg(test)]
mod tests {
    use oer_tools_os_durable::FileSystem as _;

    use super::*;

    #[test]
    fn an_edit_of_text_its_file_lacks_is_refused() {
        let Err(error) = edited(&[("chip.toml", "no such text", "x")]) else {
            panic!("an edit of absent text is applied");
        };
        assert!(
            matches!(&error, Error::Edit { path, from } if path == "chip.toml" && from == "no such text"),
            "{error}"
        );
    }

    #[test]
    fn an_edit_replaces_its_first_occurrence_and_a_new_file_is_written_whole() {
        let fs = edited(&[
            ("chip.toml", "chip = \"testchip\"", "chip = \"edited\""),
            ("notes.toml", "", "[notes]\n"),
        ])
        .unwrap();
        let chip = String::from_utf8(fs.read(&at("chip.toml")).unwrap()).unwrap();
        assert!(chip.contains("chip = \"edited\""), "{chip}");
        assert!(!chip.contains("chip = \"testchip\""), "{chip}");
        assert_eq!(fs.read(&at("notes.toml")).unwrap(), b"[notes]\n");
        // The other files are the fixture's.
        assert_eq!(
            fs.read(&at("policy.toml")).unwrap(),
            FIXTURE[3].1.as_bytes()
        );
    }

    #[test]
    fn an_edit_from_nothing_of_a_fixture_file_prefixes_it() {
        let fs = edited(&[("policy.toml", "", "# first\n")]).unwrap();
        let policy = String::from_utf8(fs.read(&at("policy.toml")).unwrap()).unwrap();
        assert_eq!(policy, format!("# first\n{}", FIXTURE[3].1));
    }
}
