//! Compile, snapshot and check the runtime, then compile and snapshot the
//! embedding bootstrap. Finalization always audits that ELF before encoding.

use super::{CompileInput, Compiled};
use crate::encode::stage_two::pack_runtime;
use crate::{Result, strict};
use oer_build_image_bundle::{ImageBundle, files};
use oer_host_os_files::Host;

pub(crate) fn cargo(
    parent: oer_host_os_process::Parent,
    input: &CompileInput<'_>,
    bundle: &mut ImageBundle,
) -> Result<Compiled> {
    let CompileInput {
        spec,
        profile,
        instrumentation,
        policy,
        reviews,
        harts,
        sections,
        installed,
        cached_polls,
        own_reviews,
        panics,
        radio,
        path,
        output,
        previous_link,
        log,
        clock,
    } = *input;
    let mut laps = oer_build_image_report::steps::Laps::start(clock);
    // Cargo's figure of each compile, the runtime's and the bootstrap's.
    let mut compiles = Vec::new();
    let root = spec.root.as_path();
    let target = profile.facts.rust_target.as_str();
    let bootstrap_package = profile.bootstrap_package();
    // The runtime and the bootstrap compile with the image's instrumentation,
    // in its own cache.
    let cache = crate::compile_cache(root, instrumentation);
    let mut values = crate::large_values::Report::new(policy.max_move_bytes);
    let mut sizes = crate::sizes::record(parent, spec, profile, instrumentation)?;
    crate::test_support::refuse(parent, root, &spec.application.package, target)?;

    // Every image uplifts into the same `<target>/firmware` of the
    // checkout's cache: each build holds it until its ELF and dependency information
    // are copied out.
    let path = path
        .map(|asked| {
            let image = crate::role::Image {
                root,
                chip: &spec.chip,
                package: &spec.application.package,
                output,
            };
            crate::role::told(parent, image, asked, log, &mut laps)
        })
        .transpose()?;
    let release = cache.join(target).join(spec.level.profile());
    let runtime_elf = {
        let runtime_cache = crate::compiler::lock_compile_cache(&cache)?;
        let mut runtime = crate::runtime_command(
            parent,
            spec,
            profile,
            "build",
            policy,
            instrumentation,
            radio,
        )?;
        runtime.env("CARGO_TARGET_DIR", &cache);
        let link_steps = output.join(super::link_steps_file("runtime"));
        crate::write_over(&Host, &link_steps, b"")?;
        runtime.env(oer_build_image_checks::linker::STEPS_ENV, &link_steps);
        crate::sizes::flags(&mut sizes, "runtime", &runtime, root)?;
        let strict = profile.facts.memory.is_some() && profile.facts.interrupts.is_some();
        let analysis = oer_build_image_checks::linker::strict::Spec {
            root: spec.root.clone(),
            chip: spec.chip.clone(),
            stack_policy: spec.stack_policy.clone(),
            harts: harts.to_vec(),
            sections,
            installed_traps: installed.to_vec(),
            stack_reviews: own_reviews.to_vec(),
            path: path.clone(),
        };
        let specification = strict::configure(&Host, &mut runtime, &analysis, output, strict)?;
        crate::cargo::ensure_fetched(parent, root)?;
        let mut build = |invalidate| -> Result<()> {
            if invalidate {
                let mut clean = crate::cargo::command(parent);
                clean
                    .current_dir(root)
                    .args([
                        "clean",
                        "--locked",
                        "--profile",
                        spec.level.profile(),
                        "--target",
                        target,
                        "-p",
                        &spec.application.package,
                    ])
                    .env("CARGO_TARGET_DIR", &cache);
                log.run(
                    &mut clean,
                    "invalidate the runtime link after a fingerprint mismatch",
                )?;
            }
            let slot = crate::exclusion::slot(&crate::host_build_root()?.join("tokens"))?;
            values = crate::large_values::build(
                parent,
                &mut runtime,
                log,
                &crate::large_values::CargoBuild {
                    root,
                    cache: &cache,
                    target,
                    profile: spec.level.profile(),
                },
                "runtime",
                output,
                &mut compiles,
            )?;
            if let Some(line) = slot.release_beside().report("the runtime is built") {
                eprintln!("warning: {line}");
            }
            Ok(())
        };
        if strict {
            strict::build_reusing(
                &Host,
                &mut build,
                output,
                previous_link,
                &release.join(&spec.application.binary),
                &specification,
                &crate::compiler::linker_binary(root),
            )?;
        } else {
            build(false)?;
        }
        laps.extend(compiles.drain(..));
        laps.extend(super::link_steps(&Host, &link_steps, "runtime")?);
        let elf = crate::snapshot(
            &release.join(&spec.application.binary),
            output,
            files::RUNTIME_ELF,
        )?;
        {
            use oer_build_image_checks::linker::strict::{PARTS, PLACEMENT, Placement, SPEC_FILE};
            let parts = if strict { &PARTS[..] } else { &[] };
            for file in parts.iter().copied().chain([PLACEMENT, SPEC_FILE]) {
                if !output.join(file).is_file() {
                    return Err(format!("the runtime linker did not produce {file}").into());
                }
                bundle.reports.push(file.to_owned());
            }
            // What the image has of its role's path; the linker recorded it.
            if let Some(path) = Placement::read(&Host, output)?.path {
                let part = oer_build_image_report::Part::Path { path };
                crate::write_new(&Host, &output.join(part.file()), part.render().as_bytes())?;
                bundle.reports.push(part.file().into());
                bundle.reports.push(crate::role::PATH_FILE.to_owned());
                oer_build_image_report::place(&mut sizes.analyzed.parts, part);
            }
        }
        if let Some(line) = runtime_cache
            .release_beside()
            .report("the runtime is linked and kept")
        {
            eprintln!("warning: {line}");
        }
        elf
    };
    let runtime_bin = output.join(files::RUNTIME_BIN);
    let mut objcopy = oer_build_repository_toolchain::command(
        parent,
        oer_build_repository_toolchain::Tool::LlvmObjcopy,
    )?;
    objcopy
        .args(["-O", "binary"])
        .arg(&runtime_elf)
        .arg(&runtime_bin);
    log.run(&mut objcopy, "flatten the stage-two runtime")?;
    let staged = profile
        .facts
        .staged
        .as_ref()
        .ok_or("a staged chip's profile names its [staged] contract")?;
    let program_texts = (|| {
        let elf = std::fs::read(&runtime_elf)?;
        Ok((crate::texts::of(&elf)?, elf))
    })();
    let (program_texts, elf) =
        program_texts.map_err(|error| log.failed("the runtime's texts", error))?;
    let symbols = crate::texts::symbols()?;
    let crc = pack_runtime(&staged.stage_two, &runtime_bin, |flat| {
        crate::texts::name_runtime(
            &program_texts,
            &symbols,
            &elf,
            staged.stage_two.crc_offset,
            flat,
        )
    })
    .map_err(|error| log.failed("runtime packing", error))?;
    drop(elf);
    eprintln!("runtime_crc32={crc:08x}");
    laps.lap("runtime: its snapshot, flattening and packing");
    {
        let checks = spec.checks.as_ref();
        let prerequisites = crate::Gates::default();
        let gates = match checks {
            Some(checks) => checks,
            None => &prerequisites,
        };
        let outcome = gates
            .runtime(
                parent,
                &crate::CheckInput {
                    // The compile's outputs are cargo's, on the host.
                    fs: &oer_host_os_files::Host,
                    root,
                    profile,
                    policy,
                    reviews,
                    elf: &runtime_elf,
                    flat: Some(&runtime_bin),
                    output,
                    stage_two_elf: None,
                    panics: Some(panics),
                    taken: values.taken("runtime", None)?,
                    installed,
                    cached_polls,
                    clock,
                },
            )
            .map_err(|error| log.failed("runtime checks", error))?;
        let mut outcome = outcome;
        laps.extend(std::mem::take(&mut outcome.steps));
        sizes.steps.extend(laps.take());
        if let Some(measured) = &outcome.sizes {
            sizes.memory.elfs.insert("runtime".into(), measured.clone());
        }
        crate::apply_outcome(
            &Host,
            gates,
            crate::CheckedElf::Runtime,
            outcome,
            bundle,
            &mut sizes,
        )?;
    }

    // The bootstrap embeds the runtime with `include_bytes!`; a stable path
    // that keeps its timestamp while its bytes are unchanged leaves the
    // bootstrap fresh.
    let bootstrap_cache = crate::compiler::lock_compile_cache(&cache)?;
    let embedded = std::path::absolute(cache.join("stage-two-runtime.bin"))?;
    crate::replace_if_changed(&Host, &runtime_bin, &embedded)?;
    let mut bootstrap = crate::cargo::command(parent);
    bootstrap
        .current_dir(root)
        .args(["build", "--locked", "-p", &bootstrap_package])
        .args(["--profile", spec.level.profile(), "--target", target])
        .env("CARGO_TARGET_DIR", &cache)
        .env("CARGO_INCREMENTAL", "0")
        .env("PSRAM_RUNTIME_BIN", &embedded);
    for (name, _) in &spec.runtime_environment {
        bootstrap.env_remove(name);
    }
    crate::link_inputs(&mut bootstrap, profile);
    crate::compiler::configure(
        parent,
        &mut bootstrap,
        &crate::compiler::of_policy(
            policy,
            instrumentation,
            root,
            &crate::linker_cache(root),
            target,
            crate::target_features::TargetFeatures::of(
                &profile.facts.isa,
                profile.facts.misaligned_access,
                target,
            )?,
        ),
    )?;
    let link_steps = output.join(super::link_steps_file("bootstrap"));
    crate::write_over(&Host, &link_steps, b"")?;
    bootstrap.env(oer_build_image_checks::linker::STEPS_ENV, &link_steps);
    crate::sizes::flags(&mut sizes, "bootstrap", &bootstrap, root)?;
    values.append(crate::large_values::build(
        parent,
        &mut bootstrap,
        log,
        &crate::large_values::CargoBuild {
            root,
            cache: &cache,
            target,
            profile: spec.level.profile(),
        },
        "bootstrap",
        output,
        &mut compiles,
    )?);
    laps.extend(compiles.drain(..));
    laps.extend(super::link_steps(&Host, &link_steps, "bootstrap")?);
    let bootstrap_elf = crate::snapshot(
        &release.join(&bootstrap_package),
        output,
        files::BOOTSTRAP_ELF,
    )?;
    if let Some(line) = bootstrap_cache
        .release_beside()
        .report("the bootstrap is built and kept")
    {
        eprintln!("warning: {line}");
    }
    laps.lap("bootstrap: its snapshot");
    sizes.steps.extend(laps.steps());
    Ok(Compiled {
        runtime_elf,
        runtime_crc32: crc,
        program_texts,
        bootstrap_elf,
        values,
        sizes,
    })
}
