//! The repository's flashable images: each is the package in a directory of
//! [`DIRECTORIES`], named by that directory, and built through the image
//! pipeline into `target/fw/<image>/`, described by its `bundle.json`.
//! `cargo fw` and the HIL harness build and load them here.

use std::{
    num::NonZeroU32,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::{Application, Gates, ImageSpec, Level, Result};
use oer_build_chip_profile::Profile;
use oer_build_image_bundle::{ImageBundle, Purpose};
use oer_build_image_checks::{Enforced, interrupts::Required};
use oer_build_image_report::Analyzed;
use oer_os_files::{FileSystem, Kind};

/// The chip every image is built for.
pub const CHIP: &str = "esp32s31";

/// Where image packages live, each with the prefix its images' names carry:
/// the examples and the probes by their directory, the HIL scenarios'
/// images as `hil-<directory>`. No two images share a name.
pub const DIRECTORIES: [(&str, &str); 3] =
    [("examples", ""), ("hil/images", "hil-"), ("hil/probes", "")];

/// Where the probes live: the only images that `--diagnostic` is for.
const PROBES: &str = "hil/probes";

/// What becomes of a check that the image breaks, as the command says it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WhenBroken {
    /// The image goes on no board ([`Enforced::for_a_board`]).
    #[default]
    Refused,
    /// `--diagnostic`: it is named, and the image goes on. For a probe alone.
    Named,
}

impl WhenBroken {
    /// By whether the command has `--diagnostic`.
    pub const fn by_flag(diagnostic: bool) -> Self {
        if diagnostic {
            Self::Named
        } else {
            Self::Refused
        }
    }

    /// The checks that stop `image` in the tree at `root` in `fs`.
    ///
    /// # Errors
    ///
    /// `--diagnostic` for an image that is no probe.
    fn enforced(self, fs: &dyn FileSystem, root: &Path, image: &str) -> Result<Enforced> {
        match self {
            Self::Refused => Ok(Enforced::for_a_board()),
            Self::Named if directory(fs, root, image)?.starts_with(root.join(PROBES)) => {
                Ok(Enforced::Reported)
            }
            Self::Named => Err(format!(
                "--diagnostic is for the probes of {PROBES} alone, and `{image}` is none"
            )
            .into()),
        }
    }

    /// Hold the built image `image`, of which `record` tells the checks, to what this lets go on a board.
    ///
    /// # Errors
    ///
    /// `--diagnostic` for an image that is no probe, or, without it, each check that the image
    /// breaks with what it found.
    pub fn hold(
        self,
        fs: &dyn FileSystem,
        root: &Path,
        image: &str,
        record: &Analyzed,
    ) -> Result<()> {
        let enforced = self.enforced(fs, root, image)?;
        let broken = record
            .broken()
            .filter(|gate| enforced.requires(&gate.check))
            .map(|gate| format!("{} ({:?}): {}", gate.check, gate.elf, gate.verdict.result()))
            .collect::<Vec<_>>();
        if broken.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "`{image}` was built with --diagnostic and breaks what a board asks of it: {}",
                broken.join("; ")
            )
            .into())
        }
    }

    /// The end of a command's last line: the flag where the command has it, and by their images
    /// the checks that they broke, given as `(image, checks)`; without the flag those are the
    /// checks that only report.
    pub fn told<'a>(self, images: impl IntoIterator<Item = (&'a str, Vec<&'a str>)>) -> String {
        let images = images.into_iter().collect::<Vec<_>>();
        if self == Self::Named && images.is_empty() {
            return "; --diagnostic".to_owned();
        }
        let named = images
            .into_iter()
            .filter(|(_, checks)| !checks.is_empty())
            .map(|(image, checks)| format!("{image} broke {}", checks.join(", ")))
            .collect::<Vec<_>>()
            .join("; ");
        match (self, named.is_empty()) {
            (Self::Refused, true) => String::new(),
            (Self::Refused, false) => format!("; checks: {named}"),
            (Self::Named, true) => "; --diagnostic: no check broken".to_owned(),
            (Self::Named, false) => format!("; --diagnostic: {named}"),
        }
    }
}

/// What an application names: an image that depends on it gets the chip's
/// feature from the build, never from its own manifest.
const ENTRY: &str = "oer";

/// An image's bundle directory below the repository `root` at `level`: the
/// product's level's directly below `target/fw/`, the other's below
/// `target/fw/<level>/`, and one shuffled by `layout_seed` below
/// `layout-<seed>/` of its level's, so that none overwrites another's
/// reports.
pub fn output(root: &Path, image: &str, level: Level, layout_seed: Option<NonZeroU32>) -> PathBuf {
    let level = match level {
        Level::Size => root.join("target/fw"),
        Level::Speed => root.join("target/fw").join(level.name()),
    };
    match layout_seed {
        None => level.join(image),
        Some(seed) => level.join(format!("layout-{seed}")).join(image),
    }
}

/// The package directory of `image` in the tree at `root` in `fs`: its
/// directory of [`DIRECTORIES`]. An image is named by its directory alone,
/// so its bundle directory stays below `target/fw/`.
fn directory(fs: &dyn FileSystem, root: &Path, image: &str) -> Result<PathBuf> {
    let roots = || {
        DIRECTORIES
            .iter()
            .map(|(directory, prefix)| format!("{directory}/{prefix}*"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if image.is_empty() || image.starts_with('.') || image.contains(['/', '\\']) {
        return Err(format!(
            "`{image}` is not an image name: name an image by its directory ({})",
            roots()
        )
        .into());
    }
    let found = DIRECTORIES
        .iter()
        .filter_map(|(directory, prefix)| {
            let name = image.strip_prefix(prefix)?;
            (!name.is_empty()).then(|| root.join(directory).join(name))
        })
        .filter(|directory| matches!(fs.kind(&directory.join("Cargo.toml")), Ok(Some(Kind::File))))
        .collect::<Vec<_>>();
    match found.as_slice() {
        [directory] => Ok(directory.clone()),
        [] => Err(format!("no image `{image}` in {}", roots()).into()),
        _ => Err(format!("image `{image}` is in more than one of {}", roots()).into()),
    }
}

/// The package of the image `image` in the tree at `root` in `fs`.
pub fn package(fs: &dyn FileSystem, root: &Path, image: &str) -> Result<String> {
    Ok(manifest(fs, root, image)?.package.name)
}

#[derive(Deserialize)]
struct Manifest {
    package: Package,
    #[serde(default)]
    dependencies: std::collections::BTreeMap<String, toml::Value>,
    #[serde(default)]
    target: std::collections::BTreeMap<String, Target>,
}

#[derive(Deserialize)]
struct Target {
    #[serde(default)]
    dependencies: std::collections::BTreeMap<String, toml::Value>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
}

fn manifest(fs: &dyn FileSystem, root: &Path, image: &str) -> Result<Manifest> {
    let path = directory(fs, root, image)?.join("Cargo.toml");
    let text = fs
        .read(&path)
        .map_err(|error| format!("no image `{image}`: {}: {error}", path.display()))
        .and_then(|bytes| {
            String::from_utf8(bytes).map_err(|error| format!("{}: {error}", path.display()))
        })?;
    toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()).into())
}

/// The features the build gives `image`: the chip's feature of the
/// feature of `oer` when the image depends on it.
fn chip_features(manifest: &Manifest, chip: &str) -> Vec<String> {
    if manifest.dependencies.contains_key(ENTRY)
        || manifest
            .target
            .values()
            .any(|target| target.dependencies.contains_key(ENTRY))
    {
        vec![format!("{ENTRY}/{chip}")]
    } else {
        Vec::new()
    }
}

/// The pipeline's spec of `image` in the tree at `root` in `fs`, whose
/// [`CHIP`] has `profile`, a check that it breaks answered as `broken` says, its code
/// and read-only data shuffled by `layout_seed`. Every check runs.
pub fn spec(
    fs: &dyn FileSystem,
    root: &Path,
    profile: &Profile,
    image: &str,
    broken: WhenBroken,
    level: Level,
    layout_seed: Option<NonZeroU32>,
) -> Result<ImageSpec> {
    let enforced = broken.enforced(fs, root, image)?;
    let manifest = manifest(fs, root, image)?;
    let features = chip_features(&manifest, CHIP);
    let package = manifest.package.name;
    Ok(ImageSpec {
        purpose: Purpose::Flash,
        root: root.to_owned(),
        chip: CHIP.to_owned(),
        application: Application {
            binary: package.clone(),
            package,
            features,
            default_features: true,
        },
        stack_policy: profile.stack_policy(),
        layout_seed,
        runtime_environment: Vec::new(),
        output: output(root, image, level, layout_seed),
        checks: Some(Gates {
            enforced,
            ..Gates::all(Required::Product)
        }),
        level,
    })
}

/// The built bundle of `image` shuffled by `layout_seed` in the tree at
/// `root` in `fs`, its flash files checked against its manifest.
pub fn bundle(
    fs: &dyn FileSystem,
    root: &Path,
    image: &str,
    layout_seed: Option<NonZeroU32>,
) -> Result<ImageBundle> {
    package(fs, root, image)?;
    // A board runs the product's level.
    let directory = output(root, image, Level::Size, layout_seed);
    ImageBundle::load(fs, &directory).map_err(|error| {
        let seed = layout_seed
            .map(|seed| format!(" --layout-seed {seed}"))
            .unwrap_or_default();
        format!(
            "image `{image}` is not built ({}: {error}); run `cargo fw build {image}{seed}`",
            directory.display()
        )
        .into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_os_files::Memory;

    /// The repository's root in a test's file system.
    const ROOT: &str = "/repository";

    /// The spec of `image` at the speed level.
    fn spec_at_speed(fs: &dyn FileSystem, image: &str, broken: WhenBroken) -> ImageSpec {
        spec(
            fs,
            Path::new(ROOT),
            &profile(),
            image,
            broken,
            Level::Speed,
            None,
        )
        .unwrap()
    }

    /// A repository holding the image manifests at `images`.
    fn repository(images: &[&str]) -> Memory {
        let fs = Memory::new();
        for image in images {
            let name = image.replace('/', "-");
            fs.put(
                &Path::new(ROOT).join(image).join("Cargo.toml"),
                format!("[package]\nname = \"oer-{name}\"\n").as_bytes(),
            )
            .unwrap();
        }
        fs
    }

    fn profile() -> Profile {
        Profile::tracked(CHIP).unwrap()
    }

    #[test]
    fn applications_scenario_images_and_probes_keep_the_pipeline_checks_and_configuration() {
        let fs = repository(&[
            "hil/probes/esp32s31-hart-1",
            "hil/images/aes",
            "hil/probes/esp32s31-rx-ring",
        ]);
        let root = Path::new(ROOT);
        for (image, package) in [
            ("esp32s31-hart-1", "oer-hil-probes-esp32s31-hart-1"),
            ("hil-aes", "oer-hil-images-aes"),
            ("esp32s31-rx-ring", "oer-hil-probes-esp32s31-rx-ring"),
        ] {
            for broken in [WhenBroken::Refused, WhenBroken::Named] {
                // A probe alone is built with `--diagnostic`.
                if broken == WhenBroken::Named && image == "hil-aes" {
                    let refused = spec(&fs, root, &profile(), image, broken, Level::Size, None)
                        .err()
                        .unwrap()
                        .to_string();
                    assert!(
                        refused.contains("--diagnostic is for the probes"),
                        "{refused}"
                    );
                    continue;
                }
                let spec = spec(&fs, root, &profile(), image, broken, Level::Size, None).unwrap();
                assert_eq!(spec.application.package, package);
                assert_eq!(spec.purpose, Purpose::Flash);
                assert_eq!(spec.output, output(root, image, Level::Size, None));
                assert_eq!(spec.output, Path::new(ROOT).join("target/fw").join(image));
                assert_eq!(spec.level, Level::Size);
                // The speed level builds the same image into its own
                // directory, so that neither overwrites the other's reports.
                let speed = spec_at_speed(&fs, image, broken);
                assert_eq!(speed.level, Level::Speed);
                assert_eq!(
                    speed.output,
                    Path::new(ROOT).join("target/fw/speed").join(image)
                );
                assert_eq!(speed.application, spec.application);
                assert_eq!(
                    spec.stack_policy,
                    Path::new("soc/espressif/esp32s31/facts/stack.toml")
                );
                assert!(spec.runtime_environment.is_empty());
                let gates = spec.checks.unwrap();
                assert_eq!(
                    gates.enforced,
                    match broken {
                        WhenBroken::Refused => Enforced::for_a_board(),
                        WhenBroken::Named => Enforced::Reported,
                    }
                );
                assert!(gates.frames && gates.stack && gates.placement);
                assert_eq!(gates.interrupts, Some(Required::Product));
            }
        }
    }

    /// The record of an image whose runtime broke `checks`, each reported.
    fn record(checks: &[&str]) -> Analyzed {
        Analyzed {
            gates: checks
                .iter()
                .map(|check| oer_build_image_report::Gate {
                    elf: oer_build_image_bundle::CheckedElf::Runtime,
                    check: (*check).to_owned(),
                    verdict: oer_build_image_report::Verdict::ReportOnly(
                        oer_build_image_report::Finding::Failed(
                            "744 bytes in image::run".to_owned(),
                        ),
                    ),
                })
                .collect(),
            ..Analyzed::default()
        }
    }

    #[test]
    fn a_built_image_that_broke_a_check_is_held_back_but_for_a_probe_with_the_flag() {
        let fs = repository(&["hil/probes/esp32s31-hart-1", "hil/images/aes"]);
        let root = Path::new(ROOT);
        let hold = |broken: WhenBroken, image, checks: &[&str]| {
            broken
                .hold(&fs, root, image, &record(checks))
                .map_err(|refused| refused.to_string())
        };
        // The panics report alone.
        assert!(hold(WhenBroken::Refused, "hil-aes", &["panics"]).is_ok());
        assert!(hold(WhenBroken::Refused, "hil-aes", &["frames"]).is_err());
        let refused = hold(WhenBroken::Refused, "esp32s31-hart-1", &["futures"]).unwrap_err();
        // The check, the function and the figure.
        assert!(
            refused.contains("futures (Runtime): failed: 744 bytes in image::run"),
            "{refused}"
        );
        assert!(hold(WhenBroken::Named, "esp32s31-hart-1", &["futures"]).is_ok());
        // An image of no probe is refused the flag itself.
        for checks in [&[][..], &["futures"]] {
            let refused = hold(WhenBroken::Named, "hil-aes", checks).unwrap_err();
            assert!(refused.contains("for the probes"), "{refused}");
        }
    }

    #[test]
    fn a_last_line_names_the_flag_whatever_was_broken() {
        let both = [("a", vec!["futures", "polls"]), ("b", vec![])];
        assert_eq!(
            WhenBroken::Named.told(both.clone()),
            "; --diagnostic: a broke futures, polls"
        );
        assert_eq!(
            WhenBroken::Named.told([("b", vec![])]),
            "; --diagnostic: no check broken"
        );
        // Nothing was built.
        assert_eq!(WhenBroken::Named.told([]), "; --diagnostic");
        assert_eq!(
            WhenBroken::Refused.told(both),
            "; checks: a broke futures, polls"
        );
        assert_eq!(WhenBroken::Refused.told([("b", vec![])]), "");
    }

    #[test]
    fn a_name_in_both_directories_or_in_none_is_refused() {
        let fs = repository(&["examples/twin", "hil/probes/twin"]);
        let root = Path::new(ROOT);
        let twin = package(&fs, root, "twin").unwrap_err().to_string();
        assert!(twin.contains("more than one"), "{twin}");
        let none = package(&fs, root, "absent").unwrap_err().to_string();
        assert!(none.contains("no image"), "{none}");
        // A directory without a manifest is no image.
        fs.put(&root.join("examples/bare/src/main.rs"), b"")
            .unwrap();
        assert!(package(&fs, root, "bare").is_err());
    }

    #[test]
    fn an_image_is_named_by_its_directory_and_never_by_a_path() {
        let fs = repository(&["hil/images/example"]);
        let root = Path::new(ROOT);
        for path in [
            "../../hil/images/station",
            "hil/images/example",
            ".station",
            "",
        ] {
            let refused = package(&fs, root, path).unwrap_err().to_string();
            assert!(refused.contains("not an image name"), "{path}: {refused}");
        }
        assert_eq!(
            package(&fs, root, "hil-example").unwrap(),
            "oer-hil-images-example"
        );
        // A HIL image is named with its root's prefix, never bare.
        assert!(package(&fs, root, "example").is_err());
    }

    #[test]
    fn a_layout_seed_reaches_the_build_and_its_image_overwrites_no_other() {
        let fs = repository(&["examples/plain"]);
        let root = Path::new(ROOT);
        let of = |level, seed| {
            spec(
                &fs,
                root,
                &profile(),
                "plain",
                WhenBroken::Refused,
                level,
                seed,
            )
            .unwrap()
        };
        let (one, two) = (NonZeroU32::new(1), NonZeroU32::new(2));
        let mut outputs = std::collections::BTreeSet::new();
        for level in [Level::Size, Level::Speed] {
            for seed in [None, one, two] {
                let spec = of(level, seed);
                assert_eq!(spec.layout_seed, seed);
                assert!(outputs.insert(spec.output));
            }
        }
        // What is missing is named with its seed.
        let error = bundle(&fs, root, "plain", two).unwrap_err().to_string();
        assert!(
            error.ends_with("run `cargo fw build plain --layout-seed 2`"),
            "{error}"
        );
    }

    #[test]
    fn an_image_on_the_entry_gets_the_chip_feature_from_the_build() {
        let fs = repository(&["examples/plain"]);
        let root = Path::new(ROOT);
        fs.put(
            &root.join("examples/entry/Cargo.toml"),
            b"[package]\nname = \"oer-examples-entry\"\n[dependencies]\noer = { path = \"../../oer\" }\n",
        )
        .unwrap();
        let entry = spec(
            &fs,
            root,
            &profile(),
            "entry",
            WhenBroken::Refused,
            Level::Size,
            None,
        )
        .unwrap();
        assert_eq!(entry.application.features, [format!("oer/{CHIP}")]);
        fs.put(
            &root.join("examples/targeted/Cargo.toml"),
            b"[package]\nname = \"oer-examples-targeted\"\n[target.'cfg(target_arch = \"riscv32\")'.dependencies]\noer = { path = \"../../oer\" }\n",
        )
        .unwrap();
        let targeted = spec(
            &fs,
            root,
            &profile(),
            "targeted",
            WhenBroken::Refused,
            Level::Size,
            None,
        )
        .unwrap();
        assert_eq!(targeted.application.features, [format!("oer/{CHIP}")]);
        let plain = spec(
            &fs,
            root,
            &profile(),
            "plain",
            WhenBroken::Refused,
            Level::Size,
            None,
        )
        .unwrap();
        assert!(plain.application.features.is_empty());
    }

    #[test]
    fn a_saved_bundle_cannot_flash_a_removed_application() {
        let fs = repository(&[]);
        let root = Path::new(ROOT);
        let profile = profile();
        for image in ["retired-wifi-station", "retired-bluetooth-controller"] {
            assert!(package(&fs, root, image).is_err());
            let output = output(root, image, Level::Size, None);
            let built = ImageBundle::new(
                &output,
                &profile,
                crate::tests::flash(),
                oer_build_image_bundle::Start::Reset,
                crate::tests::package_build(),
            );
            for segment in built.segments() {
                fs.put(&segment.file, b"fixture").unwrap();
            }
            built.publish(&fs).unwrap();
            let error = bundle(&fs, root, image, None).unwrap_err().to_string();
            assert!(error.contains("no image"), "{error}");
        }
    }
}
