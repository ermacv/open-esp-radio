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
use oer_os_files::{FileSystem, Kind};

/// The chip every image is built for.
pub const CHIP: &str = "esp32s31";

/// Where image packages live, each with the prefix its images' names carry:
/// the examples and the probes by their directory, the HIL scenarios'
/// images as `hil-<directory>`. No two images share a name.
pub const DIRECTORIES: [(&str, &str); 3] =
    [("examples", ""), ("hil/images", "hil-"), ("hil/probes", "")];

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
/// [`CHIP`] has `profile`, with the caller's enforcement policy, its code
/// and read-only data shuffled by `layout_seed`. Every check runs.
pub fn spec(
    fs: &dyn FileSystem,
    root: &Path,
    profile: &Profile,
    image: &str,
    enforced: Enforced,
    level: Level,
    layout_seed: Option<NonZeroU32>,
) -> Result<ImageSpec> {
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
    use oer_build_image_checks::Check;
    use oer_os_files::Memory;

    /// The repository's root in a test's file system.
    const ROOT: &str = "/repository";

    /// The spec of `image` at the speed level.
    fn spec_at_speed(fs: &dyn FileSystem, image: &str, enforced: Enforced) -> ImageSpec {
        spec(
            fs,
            Path::new(ROOT),
            &profile(),
            image,
            enforced,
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
            for enforced in [
                Enforced::Only(
                    [
                        Check::Interrupts,
                        Check::Stack,
                        Check::Copies,
                        Check::Futures,
                        Check::Polls,
                    ]
                    .into(),
                ),
                Enforced::Reported,
            ] {
                let spec = spec(
                    &fs,
                    root,
                    &profile(),
                    image,
                    enforced.clone(),
                    Level::Size,
                    None,
                )
                .unwrap();
                assert_eq!(spec.application.package, package);
                assert_eq!(spec.purpose, Purpose::Flash);
                assert_eq!(spec.output, output(root, image, Level::Size, None));
                assert_eq!(spec.output, Path::new(ROOT).join("target/fw").join(image));
                assert_eq!(spec.level, Level::Size);
                // The speed level builds the same image into its own
                // directory, so that neither overwrites the other's reports.
                let speed = spec_at_speed(&fs, image, enforced.clone());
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
                assert_eq!(gates.enforced, enforced);
                assert!(gates.frames && gates.stack && gates.placement);
                assert_eq!(gates.interrupts, Some(Required::Product));
            }
        }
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
                Enforced::Reported,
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
            Enforced::Reported,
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
            Enforced::Reported,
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
            Enforced::Reported,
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
