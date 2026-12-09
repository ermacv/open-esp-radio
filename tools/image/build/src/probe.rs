//! The probe images: the packages of `hil/probes/`, built with
//! `cfg(oer_probe)`.
//!
//! Only this build sets `cfg(oer_probe)`, only for a verification package,
//! and in its own target directory (`target/fw-probe`), so the production
//! build cache never sees the cfg. The probes reach the hardware through the
//! production crates' public API; no production crate reads the cfg.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};

use oer_tools_os_process::{Parent, Program};

use crate::{Result, strict};

/// The cfg the probe hooks are compiled under.
pub const PROBE_CFG: &str = "oer_probe";
/// Every package of `hil/probes/` (`<chip>-<name>`) is named after its path.
pub const PROBE_PACKAGE_PREFIX: &str = "oer-hil-probes-";
/// The target directory of probe builds, below the checkout's `target/`.
pub const TARGET_SUBDIRECTORY: &str = "fw-probe";
const PROFILE: &str = crate::Level::Size.profile();

/// The chip of the probe package `package`
/// (`oer-hil-probes-<chip>-<name>`), one of `chips`.
///
/// # Errors
///
/// `package` is not a verification package of one of `chips`.
pub fn chip_of<'a>(package: &str, chips: &'a [String]) -> Result<&'a str> {
    let rest = package.strip_prefix(PROBE_PACKAGE_PREFIX).ok_or_else(|| {
        format!("{package} is not a hil/probes package, which alone builds with cfg({PROBE_CFG})")
    })?;
    chips
        .iter()
        .find(|chip| {
            rest.strip_prefix(chip.as_str())
                .is_some_and(|name| name.starts_with('-'))
        })
        .map(String::as_str)
        .ok_or_else(|| format!("{package} names no supported chip").into())
}

/// Make `command`, which carries the chip's image compiler setup, build the
/// probe `package` for `rust_target` in the checkout `root`: the probe cfg
/// after the image compiler's flags, in the probe target directory.
/// Refuses a command without the checked image compiler flags.
pub fn command(
    mut command: Program,
    root: &Path,
    package: &str,
    rust_target: &str,
    jobs: Option<usize>,
) -> Result<Program> {
    let existing = command
        .get_envs()
        .find(|(name, _)| *name == "CARGO_ENCODED_RUSTFLAGS")
        .and_then(|(_, value)| value)
        .ok_or(
            oer_tools_image_checks::codegen::CodegenPrecondition::MissingFlag(
                "the image compiler's encoded rustflags",
            ),
        )?;
    let mut flags = existing
        .to_str()
        .ok_or("probe rustflags must be UTF-8")?
        .split('\x1f')
        .map(str::to_owned)
        .collect::<Vec<_>>();
    flags.extend(["--cfg".to_owned(), PROBE_CFG.to_owned()]);
    oer_tools_image_checks::codegen::rustflags(&flags)?;
    command
        .current_dir(root)
        .args([
            "build",
            "--profile",
            PROFILE,
            "--locked",
            "--target",
            rust_target,
            "-p",
            package,
        ])
        .env("CARGO_TARGET_DIR", target_dir(root))
        .env_remove("RUSTFLAGS")
        .env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"));
    if let Some(jobs) = jobs {
        command.arg("--jobs").arg(jobs.to_string());
    }
    Ok(command)
}

/// The target directory of probe builds in the checkout `root`.
pub fn target_dir(root: &Path) -> PathBuf {
    root.join("target").join(TARGET_SUBDIRECTORY)
}

/// The linked image of the probe `package` a build for `rust_target` left.
pub fn image(root: &Path, package: &str, rust_target: &str) -> PathBuf {
    target_dir(root)
        .join(rust_target)
        .join(PROFILE)
        .join(package)
}

/// Build the probe `package` with the probe cfg and return its image.
///
/// # Errors
///
/// `package` is not a verification package of a supported chip, or the
/// build failed.
pub fn build(parent: Parent, root: &Path, package: &str, jobs: Option<usize>) -> Result<PathBuf> {
    let chips: Vec<String> =
        oer_tools_chip_profile::Profile::all(&oer_tools_os_durable::Host, root)?
            .into_iter()
            .map(|profile| profile.facts.id)
            .collect();
    let chip = chip_of(package, &chips)?;
    let profile = oer_tools_chip_profile::Profile::load(&oer_tools_os_durable::Host, root, chip)?;
    let analysis = analysis(
        root,
        package,
        &profile,
        &crate::manifest::workspace_metadata(parent, root)?,
    )?;
    // The stacks of the harts the probe declares, as an image's: the build
    // script and the image linker size them alike.
    let policy = oer_tools_chip_profile::policy::StackPolicy::load(
        &oer_tools_os_durable::Host,
        &root.join(&analysis.stack_policy),
    )?
    .for_image(&analysis.harts)?
    .with_image_irq_stack_margin(analysis.irq_stack_margin_percent)
    .with_image_irq_stack_guard(analysis.irq_stack_guard);
    let target = profile.facts.rust_target.as_str();
    let cache = target_dir(root);
    let cache_lock = crate::compiler::lock_compile_cache(&cache)?;
    let output = root.join("target/fw/probes").join(package);
    std::fs::create_dir_all(&output)?;
    // The image compiler of the chip, as every image build of it applies it.
    let mut cargo = crate::cargo::command(parent);
    crate::compiler::configure(
        parent,
        &mut cargo,
        &crate::compiler::ImageCompiler {
            root,
            linker_target: &crate::compiler::linker_target(root),
            rust_target: target,
            target_features: crate::target_features::TargetFeatures::of(
                &profile.facts.isa,
                target,
            )?,
            max_move_bytes: policy.max_move_bytes,
            runtime_environment: policy.runtime_environment(),
            // A probe compiles the probe hooks alone, never a class.
            instrumentation: crate::instrumentation::Instrumentation::default(),
        },
    )?;
    crate::link_inputs(&mut cargo, &profile);
    let specification = strict::configure(
        &oer_tools_os_durable::Host,
        &mut cargo,
        &analysis,
        &output,
        true,
    )?;
    let mut cargo = command(cargo, root, package, target, jobs)?;
    let images = RefCell::new(Vec::new());
    let values = RefCell::new(crate::large_values::Report::new(policy.max_move_bytes));
    let log = crate::BuildLog::create(
        parent,
        &oer_tools_os_durable::Host,
        &output.join("build.log"),
    )?;
    strict::build_with_retry(
        |invalidate| {
            if invalidate {
                let status = oer_tools_os_process::owned::Child::spawn(
                    parent,
                    crate::cargo::command(parent)
                        .current_dir(root)
                        .args([
                            "clean",
                            "--locked",
                            "--profile",
                            PROFILE,
                            "--target",
                            target,
                            "-p",
                            package,
                        ])
                        .env("CARGO_TARGET_DIR", &cache),
                )?
                .wait()?;
                if !status.success() {
                    return Err(
                        format!("invalidate probe link -p {package} failed ({status})").into(),
                    );
                }
            }
            *values.borrow_mut() = crate::large_values::build(
                parent,
                &mut cargo,
                &log,
                &crate::large_values::CargoBuild {
                    root,
                    cache: &cache,
                    target,
                    profile: PROFILE,
                },
                "probe",
                &output,
            )?;
            *images.borrow_mut() = linked_images(&std::fs::read(
                output.join("probe-compiler-artifacts.jsonl"),
            )?)?;
            Ok(())
        },
        || {
            runtime_links_match(
                &oer_tools_os_durable::Host,
                &images.borrow(),
                &output,
                &specification,
                &crate::compiler::linker_target(root).join("debug/oer-image-linker"),
            )
        },
    )?;
    if let Err(error) = values.borrow_mut().publish(&output) {
        eprintln!("warning: large-values report: {error}");
    }
    if let Err(error) = values.borrow().publish_taken(&output) {
        eprintln!("warning: taken report: {error}");
    }
    for elf in images.borrow().iter() {
        let name = elf.file_name().ok_or("probe executable has no file name")?;
        let values = values.borrow();
        let report = values.taken("probe", name.to_str()).and_then(|taken| {
            oer_tools_image_checks::stack::reachability::probe(
                parent,
                oer_tools_image_checks::stack::Environment {
                    fs: &oer_tools_os_durable::Host,
                },
                root,
                &profile,
                &policy,
                oer_tools_image_checks::stack::reachability::ProbeElf {
                    path: elf,
                    output: &output.join(name),
                    taken,
                },
            )
        });
        if let Err(error) = report {
            eprintln!(
                "warning: probe reachability report for {}: {error}",
                elf.display()
            );
        }
    }
    if let Some(line) = cache_lock.release_beside().report("the probes are built") {
        eprintln!("warning: {line}");
    }
    Ok(image(root, package, target))
}

/// Cargo reports executables for both newly linked and Fresh binaries.
/// The image linker's analysis specification of the probe `package` of
/// `profile`'s chip, from the workspace `metadata`: a diagnostic image, whose
/// interrupt stacks are sized as an image's (a proven bound, else the size
/// it declares), running the harts it declares like an image does, so a
/// secondary it launches links its launch template's stacks.
fn analysis(
    root: &Path,
    package: &str,
    profile: &oer_tools_chip_profile::Profile,
    metadata: &serde_json::Value,
) -> Result<oer_tools_image_checks::linker::strict::Spec> {
    no_proven_task_stack(metadata, package)?;
    let irq_stacks = crate::irq_stack::of_metadata(metadata, package, profile)?;
    Ok(oer_tools_image_checks::linker::strict::Spec {
        root: root.to_owned(),
        chip: profile.facts.id.clone(),
        stack_policy: profile.stack_policy(),
        task_stack_proven: false,
        harts: crate::harts::of_metadata(metadata, package, profile)?,
        irq_stacks: irq_stacks.declared,
        irq_stack_margin_percent: irq_stacks.margin_percent,
        irq_stack_guard: irq_stacks.guard,
        // A probe's task stacks are never declared proven: its reserve is the
        // policy's.
        task_stack_reserve_bytes: None,
        hot: crate::hot::of_metadata(metadata, package)?,
        installed_traps: crate::installed_trap::of_metadata(metadata, package)?,
    })
}

/// A probe build proves no task stack: a manifest that declares one proven
/// is refused, naming the build that proves it.
fn no_proven_task_stack(metadata: &serde_json::Value, package: &str) -> Result<()> {
    if crate::task_stack::of_metadata(metadata, package)?.proven {
        return Err(format!(
            "{package} declares `task-stack = \"proven\"`, which `cargo fw probe` does not \
             prove: `cargo fw build` proves it"
        )
        .into());
    }
    Ok(())
}

fn linked_images(messages: &[u8]) -> Result<Vec<PathBuf>> {
    let mut images = Vec::new();
    for line in messages
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let message: serde_json::Value = serde_json::from_slice(line)?;
        if message.get("reason").and_then(serde_json::Value::as_str) == Some("compiler-artifact")
            && let Some(path) = message
                .get("executable")
                .and_then(serde_json::Value::as_str)
        {
            images.push(path.into());
        }
    }
    if images.is_empty() {
        return Err("cargo reported no linked probe images".into());
    }
    Ok(images)
}

/// Whether every runtime image of `images` in `fs` keeps the link its
/// placement record in `output` names (`strict::restore_if_matching`).
fn runtime_links_match(
    fs: &dyn oer_tools_os_durable::FileSystem,
    images: &[PathBuf],
    output: &Path,
    specification: &Path,
    linker: &Path,
) -> Result<bool> {
    for image in images {
        let bytes = fs.read(image)?;
        let elf = oer_tools_analysis_elf::Executable::read(&bytes)?;
        // The runtime script defines this boundary. The package's other
        // binary uses a standalone script and writes no placement record.
        if elf.symbol("__runtime_image_start").is_some()
            && !strict::restore_if_matching(fs, output, None, image, specification, linker)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probe_that_declares_a_proven_task_stack_is_refused_naming_cargo_fw_build() {
        let metadata = |open_radio: serde_json::Value| {
            serde_json::json!({ "packages": [
                { "name": "probe", "metadata": { "open-radio": open_radio } },
            ] })
        };
        let error = no_proven_task_stack(
            &metadata(serde_json::json!({ "task-stack": "proven" })),
            "probe",
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("cargo fw build"), "{error}");
        assert!(
            no_proven_task_stack(&metadata(serde_json::json!({ "harts": ["boot"] })), "probe")
                .is_ok()
        );
    }

    fn chips() -> Vec<String> {
        vec!["esp32s31".into(), "esp32x9".into()]
    }

    #[test]
    fn only_a_verification_package_of_a_known_chip_is_a_probe() {
        let chips = chips();
        assert_eq!(
            chip_of("oer-hil-probes-esp32s31-rx-ring", &chips).unwrap(),
            "esp32s31"
        );
        assert_eq!(
            chip_of("oer-hil-probes-esp32x9-radio", &chips).unwrap(),
            "esp32x9"
        );
        assert!(chip_of("oer-examples-example", &chips).is_err());
        assert!(chip_of("oer-hil-probes-esp32s3-probe", &chips).is_err());
        assert!(chip_of("oer-hil-probes-esp32s31", &chips).is_err());
    }

    #[test]
    fn a_probe_that_launches_hart_1_links_hart_1s_stacks() {
        let root = Path::new("/repository");
        let profile = oer_tools_chip_profile::Profile::tracked("esp32s31").unwrap();
        let fs = oer_tools_os_durable::Memory::new();
        fs.put(
            &root.join(profile.stack_policy()),
            include_bytes!("../../../../chips/esp32s31/facts/stack.toml"),
        )
        .unwrap();
        let metadata = serde_json::json!({"packages": [
            {"name": "two-harts", "metadata": {"open-radio": {"harts": ["boot", 1]}}},
            {"name": "boot-hart", "metadata": null},
        ]});
        let policy = |package: &str| {
            let spec = analysis(root, package, &profile, &metadata).unwrap();
            oer_tools_chip_profile::policy::StackPolicy::load(&fs, &root.join(&spec.stack_policy))
                .unwrap()
                .for_image(&spec.harts)
                .unwrap()
        };
        let hart1 = |package: &str| {
            let policy = policy(package);
            let stacks = &policy.core[&1];
            (
                stacks.task_stack.used().is_some(),
                stacks.interrupt_stack.used().is_some(),
            )
        };
        assert_eq!(hart1("two-harts"), (true, true));
        assert_eq!(hart1("boot-hart"), (false, false));
        let irq1 = |package: &str| {
            policy(package)
                .runtime_environment()
                .into_iter()
                .find(|(name, _)| name == "OPEN_RADIO_IRQ_STACK_HART1_BYTES")
                .map(|(_, bytes)| bytes)
        };
        assert_ne!(irq1("two-harts").as_deref(), Some("0"));
        assert_eq!(irq1("boot-hart").as_deref(), Some("0"));
    }

    #[test]
    fn a_probe_build_adds_the_cfg_in_its_own_target_directory() {
        let root = Path::new("/checkout");
        let mut compiler = Program::new("cargo");
        let pinned = "-Zmerge-functions=disabled\x1f-C\x1flinker=image-linker";
        compiler.env("CARGO_ENCODED_RUSTFLAGS", pinned);
        let command = command(
            compiler,
            root,
            "oer-hil-probes-esp32s31-rx-ring",
            "rv",
            None,
        )
        .unwrap();
        let env: Vec<_> = command.get_envs().collect();
        assert!(env.contains(&(
            std::ffi::OsStr::new("CARGO_TARGET_DIR"),
            Some(Path::new("/checkout/target/fw-probe").as_os_str())
        )));
        let flags = env
            .iter()
            .find(|(name, _)| *name == "CARGO_ENCODED_RUSTFLAGS")
            .and_then(|(_, value)| *value)
            .unwrap();
        // The image compiler's flags stay; the probe cfg follows them.
        assert_eq!(flags, format!("{pinned}\x1f--cfg\x1f{PROBE_CFG}").as_str());
        assert!(env.contains(&(std::ffi::OsStr::new("RUSTFLAGS"), None)));
        assert!(super::command(Program::new("cargo"), root, "probe", "rv", None).is_err());
    }

    #[test]
    fn both_fresh_and_rebuilt_executables_are_validated_in_a_mixed_probe_package() {
        use object::{
            Architecture, BinaryFormat, Endianness, SectionKind, SymbolFlags, SymbolKind,
            SymbolScope,
            write::{Object, Symbol, SymbolSection},
        };
        use oer_tools_image_checks::linker::strict::{FRAGMENT, Fingerprint, PLACEMENT, Placement};

        let fs = oer_tools_os_durable::Memory::new();
        let root = Path::new("/probes");
        let ordinary = root.join("probe");
        let runtime = root.join("probe-dma");
        let make_elf = |symbol: &str, value: u8| {
            let mut object =
                Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
            let section = object.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
            object.append_section_data(section, &[value; 4], 4);
            object.add_symbol(Symbol {
                name: symbol.as_bytes().to_vec(),
                value: 0,
                size: 4,
                kind: SymbolKind::Text,
                scope: SymbolScope::Linkage,
                weak: false,
                section: SymbolSection::Section(section),
                flags: SymbolFlags::None,
            });
            // A link of it at zero: a static executable.
            let mut bytes = object.write().unwrap();
            bytes[16..18].copy_from_slice(&2u16.to_le_bytes());
            bytes
        };
        fs.put(&ordinary, &make_elf("ordinary_entry", 0)).unwrap();
        fs.put(&runtime, &make_elf("__runtime_image_start", 0))
            .unwrap();
        let specification = root.join("image-linker.toml");
        let linker = root.join("linker");
        for path in [&specification, &linker] {
            fs.put(path, b"analysis").unwrap();
        }
        let matches = |images: &[PathBuf]| {
            runtime_links_match(&fs, images, root, &specification, &linker).unwrap()
        };
        // A standalone bin needs no record, but a reused runtime without
        // one must invalidate the package instead of passing unexamined.
        assert!(matches(std::slice::from_ref(&ordinary)));
        assert!(!matches(std::slice::from_ref(&runtime)));
        let digest = |path: &Path| oer_tools_os_durable::sha256_file(&fs, path).unwrap();
        let placement = Placement {
            fingerprint: Some(Fingerprint {
                elf_sha256: digest(&runtime),
                linker_sha256: digest(&linker),
                inputs: [(specification.clone(), digest(&specification))].into(),
            }),
            ..Placement::default()
        };
        fs.put(
            &root.join(PLACEMENT),
            toml::to_string(&placement).unwrap().as_bytes(),
        )
        .unwrap();
        fs.put(&root.join(FRAGMENT), placement.fragment().as_bytes())
            .unwrap();
        for fresh in [false, true] {
            let messages = [
                serde_json::json!({"reason":"compiler-artifact", "executable":null}),
                serde_json::json!({"reason":"compiler-artifact", "executable":ordinary, "fresh":fresh}),
                serde_json::json!({"reason":"compiler-artifact", "executable":runtime, "fresh":fresh}),
                serde_json::json!({"reason":"build-finished", "success":true}),
            ].map(|message| message.to_string()).join("\n");
            let images = linked_images(messages.as_bytes()).unwrap();
            assert_eq!(images, [ordinary.clone(), runtime.clone()]);
            assert!(matches(&images));
            fs.put(&runtime, &make_elf("__runtime_image_start", 1))
                .unwrap();
            assert!(!matches(&images));
            fs.put(&runtime, &make_elf("__runtime_image_start", 0))
                .unwrap();
        }
        assert!(linked_images(b"{\"reason\":\"build-finished\"}\n").is_err());
        assert!(linked_images(b"invalid JSON\n").is_err());
    }
}
