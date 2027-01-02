//! Building an image through the image pipeline and printing its
//! analysis reports; where images live and what their bundle is belong to
//! `oer_build_image_build::images`.

use std::{num::NonZeroU32, path::Path};

pub use oer_build_image_build::Built;
pub use oer_build_image_build::images::CHIP;
pub use oer_build_image_build::images::WhenBroken;
use oer_build_image_build::{Result, images};
use oer_build_image_bundle::ImageBundle;
use oer_host_os_files::{FileSystem, Host};

/// The features a build asks of the image package, in Cargo's words.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Choice {
    /// `--features`: beside the defaults.
    pub features: Vec<String>,
    /// The package's default features, off with `--no-default-features`.
    pub default_features: bool,
    /// What the code is optimised for, `--level`: the product's size by
    /// default.
    pub level: oer_build_image_build::Level,
    /// What the code and the read-only data are shuffled by,
    /// `--layout-seed`: the linker's natural order by default.
    pub layout_seed: Option<NonZeroU32>,
}

/// Build `image` into its bundle: a check that it breaks is answered as `broken` says.
pub fn build(
    parent: oer_host_os_process::Parent,
    root: &Path,
    image: &str,
    broken: WhenBroken,
    binary: Option<&str>,
    choice: &Choice,
) -> Result<Built> {
    // The tree and the bundle are the host's.
    let profile = oer_build_image_build::profile(&oer_host_os_files::Host, root, CHIP)?;
    let built = oer_build_image_build::build(
        parent,
        &specification(&Host, root, &profile, image, broken, binary, choice)?,
    )?;
    for warning in built.report.warnings() {
        eprintln!("warning: {warning}");
    }
    oer_build_image_build::index::write(&Host, root)?;
    Ok(built)
}

/// Print the frame and panic inventories of `bundle`: what `build` is run for.
pub fn print_tables(bundle: &ImageBundle) -> Result<()> {
    write_analysis_reports(&Host, bundle, &mut std::io::stderr().lock())
}

/// Print what one who runs `image` has to know of its checks: a line where each of them passed, the inventories where
/// one did not.
pub fn print_summary(
    image: &str,
    bundle: &ImageBundle,
    report: &oer_build_image_report::Report,
) -> Result<()> {
    if report.analysis.broken().next().is_some() {
        print_tables(bundle)?;
    }
    eprintln!("fw: {}", summary(&Host, image, bundle, report)?);
    Ok(())
}

/// The image, the octets of its application, its panic sites and where its report is.
fn summary(
    fs: &dyn FileSystem,
    image: &str,
    bundle: &ImageBundle,
    report: &oer_build_image_report::Report,
) -> Result<String> {
    let application = bundle
        .segments()
        .into_iter()
        .find(|segment| segment.file.ends_with("application.bin"))
        .ok_or_else(|| format!("the bundle of {image} has no application"))?;
    let sites = report.analysis.parts.iter().map(|part| match part {
        oer_build_image_report::Part::Panics { panics, .. } => panics.sites.len(),
        _ => 0,
    });
    Ok(format!(
        "{image} is {} bytes with {} panic sites; its report is {}",
        fs.metadata(&application.file)?.len,
        sites.sum::<usize>(),
        bundle.path(oer_build_image_report::page::FILE).display()
    ))
}

/// The built bundle of `image` shuffled by `layout_seed` and its record, held to what `broken`
/// lets go on a board.
pub fn held(
    fs: &dyn FileSystem,
    root: &Path,
    image: &str,
    broken: WhenBroken,
    layout_seed: Option<NonZeroU32>,
) -> Result<(ImageBundle, oer_build_image_report::Report)> {
    let bundle = images::bundle(fs, root, image, layout_seed)?;
    let report = oer_build_image_report::Report::read(fs, &bundle.directory)
        .map_err(|error| format!("what `{image}` broke is not told: {error}"))?;
    broken.hold(fs, root, image, &report.analysis)?;
    Ok((bundle, report))
}

/// The pipeline's spec of `image` in the tree at `root` in `fs`, whose
/// chip has `profile`: its package's `binary` instead of the default one,
/// and the features of `choice`.
fn specification(
    fs: &dyn FileSystem,
    root: &Path,
    profile: &oer_build_chip_profile::Profile,
    image: &str,
    broken: WhenBroken,
    binary: Option<&str>,
    choice: &Choice,
) -> Result<oer_build_image_build::ImageSpec> {
    let mut specification = images::spec(
        fs,
        root,
        profile,
        image,
        broken,
        choice.level,
        choice.layout_seed,
    )?;
    if let Some(binary) = binary {
        specification.application.binary = binary.to_owned();
    }
    specification
        .application
        .features
        .extend(choice.features.iter().cloned());
    specification.application.default_features = choice.default_features;
    Ok(specification)
}

/// Print the frame and panic inventories of `bundle` in `fs`, including
/// every reported location.
fn write_analysis_reports(
    fs: &dyn FileSystem,
    bundle: &ImageBundle,
    output: &mut impl std::io::Write,
) -> Result<()> {
    use oer_build_image_report::{CheckedElf, frames_file, panics_file};

    for report in &bundle.reports {
        if [
            frames_file(CheckedElf::Runtime),
            frames_file(CheckedElf::Bootstrap),
            panics_file(CheckedElf::Runtime),
            panics_file(CheckedElf::Bootstrap),
        ]
        .contains(&report.as_str())
        {
            writeln!(
                output,
                "fw: {report}\n{}",
                String::from_utf8(fs.read(&bundle.path(report))?)?
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_build_image_build::images::{bundle, output};
    use oer_build_image_bundle::Purpose;
    use oer_host_os_files::Memory;

    /// The repository's root in a test's file system.
    const ROOT: &str = "/repository";

    /// A repository holding two probes' manifests.
    fn repository() -> Memory {
        let fs = Memory::new();
        for (directory_name, package) in [
            (
                "hil/probes/esp32s31-hart-1",
                "oer-hil-probes-esp32s31-hart-1",
            ),
            (
                "hil/probes/esp32s31-timer-facts",
                "oer-hil-probes-esp32s31-timer-facts",
            ),
        ] {
            fs.put(
                &Path::new(ROOT).join(directory_name).join("Cargo.toml"),
                format!("[package]\nname = \"{package}\"\n").as_bytes(),
            )
            .unwrap();
        }
        fs
    }

    fn profile() -> oer_build_chip_profile::Profile {
        oer_build_chip_profile::Profile::tracked(CHIP).unwrap()
    }

    #[test]
    fn the_features_join_the_package_defaults() {
        let fs = repository();
        let root = Path::new(ROOT);
        let features = ["station".to_owned()];
        let spec = specification(
            &fs,
            root,
            &profile(),
            "esp32s31-hart-1",
            WhenBroken::Refused,
            None,
            &Choice {
                features: features.to_vec(),
                default_features: true,
                level: oer_build_image_build::Level::Size,
                layout_seed: None,
            },
        )
        .unwrap();
        assert_eq!(spec.application.features, features);
        assert!(spec.application.default_features);
        let plain = specification(
            &fs,
            root,
            &profile(),
            "esp32s31-hart-1",
            WhenBroken::Refused,
            None,
            &Choice {
                features: Vec::new(),
                default_features: true,
                level: oer_build_image_build::Level::Size,
                layout_seed: None,
            },
        )
        .unwrap();
        assert!(plain.application.features.is_empty());
        let measuring = specification(
            &fs,
            root,
            &profile(),
            "esp32s31-hart-1",
            WhenBroken::Refused,
            None,
            &Choice {
                features: Vec::new(),
                default_features: false,
                level: oer_build_image_build::Level::Size,
                layout_seed: None,
            },
        )
        .unwrap();
        assert!(
            !measuring.application.default_features,
            "--no-default-features"
        );
        let binary = specification(
            &fs,
            root,
            &profile(),
            "esp32s31-hart-1",
            WhenBroken::Refused,
            Some("other"),
            &Choice::default(),
        )
        .unwrap();
        assert_eq!(binary.application.binary, "other");
    }

    /// Where a test's bundle places its files: a fixture, as no test here
    /// reads the offsets.
    fn flash() -> std::collections::BTreeMap<oer_build_image_bundle::Content, u32> {
        use oer_build_image_bundle::Content;
        std::collections::BTreeMap::from([
            (Content::Bootloader, 0x2000),
            (Content::PartitionTable, 0x8000),
            (Content::Application, 0x10000),
        ])
    }

    /// The build of a test's bundle: a package with its defaults.
    fn package_build() -> oer_build_image_bundle::Build {
        oer_build_image_bundle::Build::Package(oer_build_image_bundle::BuildChoice {
            features: Vec::new(),
            default_features: true,
            instrumentation: Vec::new(),
        })
    }

    #[test]
    fn frame_and_panic_reports_print_locations_for_both_elfs() {
        let fs = Memory::new();
        let profile = profile();
        let mut bundle = ImageBundle::new(
            Path::new("/bundle"),
            &profile,
            flash(),
            oer_build_image_bundle::Start::Reset,
            package_build(),
        );
        for (name, text) in [
            ("runtime-frames.txt", "4097\tover limit\truntime::large"),
            ("bootstrap-frames.txt", "8192\tover limit\tboot::large"),
            (
                "runtime-panics.txt",
                "hal\t1\t0\nHAL::call at 0x00001024 calls panic",
            ),
            (
                "bootstrap-panics.txt",
                "unnamed\t1\t0\n_start at 0x00001028 calls panic",
            ),
        ] {
            fs.put(&bundle.path(name), text.as_bytes()).unwrap();
            bundle.reports.push(name.into());
        }
        // Unrelated reports are handled by their own output paths.
        bundle.reports.push("placement.txt".into());
        let mut output = Vec::new();
        write_analysis_reports(&fs, &bundle, &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        for expected in [
            "runtime::large",
            "boot::large",
            "hal\t1\t0",
            "unnamed\t1\t0",
            "0x00001024",
            "0x00001028",
        ] {
            assert!(text.contains(expected), "{text}");
        }
        assert!(!text.contains("placement.txt"), "{text}");
    }

    #[test]
    fn a_bundle_whose_record_says_nothing_of_its_checks_is_not_flashed() {
        let fs = repository();
        let root = Path::new(ROOT);
        let output = output(
            root,
            "esp32s31-hart-1",
            oer_build_image_build::Level::Size,
            None,
        );
        let built = ImageBundle::new(
            &output,
            &profile(),
            flash(),
            oer_build_image_bundle::Start::Reset,
            package_build(),
        );
        for segment in built.segments() {
            fs.put(&segment.file, b"fixture").unwrap();
        }
        fs.put(&output.join(oer_build_image_report::FILE), b"no record")
            .unwrap();
        built.publish(&fs).unwrap();
        for broken in [WhenBroken::Refused, WhenBroken::Named] {
            let refused = held(&fs, root, "esp32s31-hart-1", broken, None)
                .unwrap_err()
                .to_string();
            assert!(refused.contains("broke is not told"), "{refused}");
        }
    }

    #[test]
    fn flash_and_run_cannot_write_an_analysis_bundle_in_the_normal_directory() {
        let fs = repository();
        let root = Path::new(ROOT);
        let profile = profile();
        let output = output(
            root,
            "esp32s31-timer-facts",
            oer_build_image_build::Level::Size,
            None,
        );
        for purpose in [Purpose::Analysis, Purpose::Flash] {
            let mut built = ImageBundle::new(
                &output,
                &profile,
                flash(),
                oer_build_image_bundle::Start::Reset,
                package_build(),
            );
            built.purpose = purpose;
            for segment in built.segments() {
                fs.put(&segment.file, b"fixture").unwrap();
            }
            built.publish(&fs).unwrap();
            // Every command's write_image uses this loader, then the common
            // board writer requests a flash snapshot before writing.
            let loaded = bundle(&fs, root, "esp32s31-timer-facts", None).unwrap();
            let snapshot = loaded.snapshot(&fs);
            if purpose == Purpose::Analysis {
                assert!(
                    snapshot
                        .unwrap_err()
                        .to_string()
                        .contains("purpose Analysis")
                );
            } else {
                assert!(snapshot.is_ok());
            }
        }
    }
}
