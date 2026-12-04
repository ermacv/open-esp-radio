//! Validate Cargo's cached runtime link against the linker's actual inputs.

use crate::Result;
use oer_tools_image_checks::linker::strict::{
    FRAGMENT, Fingerprint, PLACEMENT, Placement, SPEC_ENV, SPEC_FILE, Spec,
};
use oer_tools_os_durable::{FileSystem, Kind};
use oer_tools_os_process::Program;
use std::path::{Path, PathBuf};

/// Write the image linker's analysis specification of `spec` into `output`
/// in `fs` and name it to `command`; without an `interrupts` contract, the
/// linker's empty results too.
pub(crate) fn configure(
    fs: &dyn FileSystem,
    command: &mut Program,
    spec: &Spec,
    output: &Path,
    interrupts: bool,
) -> Result<PathBuf> {
    let analysis = Spec {
        root: fs.canonicalize(&spec.root)?,
        chip: spec.chip.clone(),
        stack_policy: fs.canonicalize(&spec.root.join(&spec.stack_policy))?,
        task_stack_proven: spec.task_stack_proven,
        harts: spec.harts.clone(),
        irq_stacks: spec.irq_stacks.clone(),
        irq_stack_margin_percent: spec.irq_stack_margin_percent,
        irq_stack_guard: spec.irq_stack_guard,
        task_stack_reserve_bytes: spec.task_stack_reserve_bytes,
        hot: spec.hot,
    };
    let path = std::path::absolute(output.join(SPEC_FILE))?;
    crate::write_over(fs, &path, toml::to_string(&analysis)?.as_bytes())?;
    // Only an image without an interrupt contract has known empty results
    // before Cargo runs. A reused strict link must keep its original record.
    if !interrupts {
        crate::write_over(fs, &output.join(FRAGMENT), b"")?;
        crate::write_over(
            fs,
            &output.join(PLACEMENT),
            toml::to_string(&Placement::default())?.as_bytes(),
        )?;
    }
    command.env(SPEC_ENV, &path);
    Ok(path)
}

pub(crate) fn build_with_retry(
    mut build: impl FnMut(bool) -> Result<()>,
    mut matches: impl FnMut() -> Result<bool>,
) -> Result<()> {
    build(false)?;
    if matches()? {
        return Ok(());
    }
    eprintln!("runtime link fingerprint differs; rebuilding the runtime package once");
    build(true)?;
    if !matches()? {
        return Err(
            "runtime link fingerprint still differs after rebuilding the runtime package".into(),
        );
    }
    Ok(())
}

/// Whether the runtime link that `published` (or `output`, where a linker
/// run wrote one) records in `fs` is the one of `elf`, `specification` and
/// `linker`; if so, its record and fragment are restored into `output`.
pub(crate) fn restore_if_matching(
    fs: &dyn FileSystem,
    output: &Path,
    published: &Path,
    elf: &Path,
    specification: &Path,
    linker: &Path,
) -> Result<bool> {
    // A linker invocation writes into staging. Cargo Fresh leaves it absent,
    // so validate the published record and restore it with its exact fragment.
    let source = if matches!(fs.kind(&output.join(PLACEMENT)), Ok(Some(Kind::File))) {
        output
    } else {
        published
    };
    let placement = match placement(fs, source) {
        Ok(placement) => placement,
        Err(error) => {
            eprintln!("runtime placement record cannot validate the link: {error}");
            return Ok(false);
        }
    };
    let Some(fingerprint) = &placement.fingerprint else {
        return Ok(false);
    };
    if !fingerprint_matches(fs, fingerprint, elf, specification, linker)? {
        return Ok(false);
    }
    let fragment = match fs.read(&source.join(FRAGMENT)) {
        Ok(fragment) => fragment,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if fragment != placement.fragment().as_bytes() {
        return Ok(false);
    }
    if source != output {
        for file in [FRAGMENT, PLACEMENT] {
            crate::write_over(fs, &output.join(file), &fs.read(&source.join(file))?)?;
        }
    }
    Ok(true)
}

/// The placement record in `directory` in `fs`, the empty one where there
/// is none (as `Placement::read` reads the host's).
fn placement(fs: &dyn FileSystem, directory: &Path) -> Result<Placement> {
    match fs.read(&directory.join(PLACEMENT)) {
        Ok(bytes) => Ok(toml::from_str(std::str::from_utf8(&bytes)?)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Placement::default()),
        Err(error) => Err(error.into()),
    }
}

/// Whether `fingerprint` names `specification` and every file it names
/// (`elf`, `linker` and its inputs) still has its digest in `fs`; a file
/// that is gone does not match (as `Fingerprint::matches` reads the
/// host's).
fn fingerprint_matches(
    fs: &dyn FileSystem,
    fingerprint: &Fingerprint,
    elf: &Path,
    specification: &Path,
    linker: &Path,
) -> Result<bool> {
    if !fingerprint
        .inputs
        .contains_key(&std::path::absolute(specification)?)
    {
        return Ok(false);
    }
    for (path, expected) in [
        (elf, &fingerprint.elf_sha256),
        (linker, &fingerprint.linker_sha256),
    ]
    .into_iter()
    .chain(
        fingerprint
            .inputs
            .iter()
            .map(|(path, digest)| (path.as_path(), digest)),
    ) {
        match oer_tools_os_durable::sha256_file(fs, path) {
            Ok(digest) if &digest == expected => {}
            Ok(_) => return Ok(false),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Ok(false);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_os_durable::Memory;

    #[test]
    fn configuring_interrupt_analysis_does_not_erase_linker_results() {
        let fs = Memory::new();
        let root = Path::new("/checkout");
        fs.put(&root.join("stack.toml"), b"policy").unwrap();
        let spec = Spec {
            root: root.to_owned(),
            chip: "test".into(),
            stack_policy: "stack.toml".into(),
            task_stack_proven: false,
            harts: Vec::new(),
            irq_stacks: Vec::new(),
            irq_stack_margin_percent: None,
            irq_stack_guard: oer_tools_chip_profile::policy::IrqStackGuard::Placed,
            task_stack_reserve_bytes: None,
            hot: None,
        };
        let mut command = Program::new("not-executed");
        let path = configure(&fs, &mut command, &spec, root, true).unwrap();
        assert_eq!(path, root.join(SPEC_FILE));
        let written: Spec =
            toml::from_str(std::str::from_utf8(&fs.read(&path).unwrap()).unwrap()).unwrap();
        assert_eq!(written.stack_policy, root.join("stack.toml"));
        assert!(
            command
                .get_envs()
                .any(|(name, value)| name == SPEC_ENV && value == Some(path.as_os_str()))
        );
        assert_eq!(fs.kind(&root.join(FRAGMENT)).unwrap(), None);
        assert_eq!(fs.kind(&root.join(PLACEMENT)).unwrap(), None);
        for file in [FRAGMENT, PLACEMENT] {
            fs.put(&root.join(file), b"preserved").unwrap();
        }
        configure(&fs, &mut command, &spec, root, true).unwrap();
        for file in [FRAGMENT, PLACEMENT] {
            assert_eq!(fs.read(&root.join(file)).unwrap(), b"preserved");
        }
        configure(&fs, &mut command, &spec, root, false).unwrap();
        assert_eq!(fs.read(&root.join(FRAGMENT)).unwrap(), b"");
        assert!(placement(&fs, root).unwrap().functions.is_empty());
        // A policy that is not there is refused before anything is written.
        let missing = Spec {
            stack_policy: "gone.toml".into(),
            ..spec
        };
        let other = Path::new("/other");
        assert!(configure(&fs, &mut command, &missing, other, false).is_err());
        assert_eq!(fs.kind(other).unwrap(), None);
    }

    #[test]
    fn reused_elf_keeps_its_nonempty_selection_and_fragment_in_the_new_bundle() {
        use oer_tools_image_checks::linker::strict::PlacedFunction;
        let fs = Memory::new();
        let root = Path::new("/work");
        let output = root.join("staging");
        let published = root.join("published");
        let elf = root.join("runtime.elf");
        let linker = root.join("linker");
        let specification = output.join(SPEC_FILE);
        for path in [&elf, &linker, &specification] {
            fs.put(path, b"unchanged").unwrap();
        }
        let digest = oer_tools_os_durable::sha256_bytes(b"unchanged");
        let placed = Placement {
            irq_stacks: Vec::new(),
            task_stacks: Vec::new(),
            functions: vec![PlacedFunction {
                name: "strict".into(),
                symbol: "strict".into(),
                file: "input.o".into(),
                section: ".assembly".into(),
                section_index: 1,
                size: 4,
                section_bytes: 8,
                other_symbols: vec!["neighbour".into()],
            }],
            fingerprint: Some(Fingerprint {
                elf_sha256: digest.clone(),
                linker_sha256: digest.clone(),
                inputs: [(specification.clone(), digest)].into(),
            }),
        };
        let text = toml::to_string(&placed).unwrap();
        // No published record yet: nothing to reuse.
        assert!(
            !restore_if_matching(&fs, &output, &published, &elf, &specification, &linker).unwrap()
        );
        fs.put(&published.join(PLACEMENT), text.as_bytes()).unwrap();
        // A record without its fragment is not reused.
        assert!(
            !restore_if_matching(&fs, &output, &published, &elf, &specification, &linker).unwrap()
        );
        fs.put(&published.join(FRAGMENT), placed.fragment().as_bytes())
            .unwrap();
        assert!(
            restore_if_matching(&fs, &output, &published, &elf, &specification, &linker).unwrap()
        );
        assert_eq!(fs.read(&output.join(PLACEMENT)).unwrap(), text.as_bytes());
        assert_eq!(
            fs.read(&output.join(FRAGMENT)).unwrap(),
            placed.fragment().as_bytes()
        );
        assert_eq!(
            placement(&fs, &output).unwrap().functions[0].other_symbols,
            ["neighbour"]
        );
        // Another ELF, another linker, a gone input or another
        // specification does not match.
        fs.put(&elf, b"another build").unwrap();
        assert!(
            !restore_if_matching(&fs, &output, &published, &elf, &specification, &linker).unwrap()
        );
        fs.put(&elf, b"unchanged").unwrap();
        fs.put(&linker, b"another linker").unwrap();
        assert!(
            !restore_if_matching(&fs, &output, &published, &elf, &specification, &linker).unwrap()
        );
        fs.put(&linker, b"unchanged").unwrap();
        fs.remove_file(&specification).unwrap();
        assert!(
            !restore_if_matching(&fs, &output, &published, &elf, &specification, &linker).unwrap()
        );
        fs.put(&specification, b"unchanged").unwrap();
        assert!(
            !restore_if_matching(&fs, &output, &published, &elf, &root.join("other"), &linker)
                .unwrap()
        );
    }

    #[test]
    fn fresh_fingerprint_never_cleans_and_stale_fingerprint_rebuilds_exactly_once() {
        for checks in [vec![true], vec![false, true], vec![false, false]] {
            let mut builds = Vec::new();
            let mut checks_iter = checks.iter();
            let result = build_with_retry(
                |invalidate| {
                    builds.push(invalidate);
                    Ok(())
                },
                || {
                    Ok(*checks_iter
                        .next()
                        .expect("unexpected extra fingerprint check"))
                },
            );
            assert_eq!(
                builds,
                if checks.len() == 1 {
                    vec![false]
                } else {
                    vec![false, true]
                }
            );
            assert_eq!(result.is_ok(), *checks.last().unwrap());
            assert_eq!(checks_iter.next(), None);
            if let Err(error) = result {
                assert!(error.to_string().contains("still differs"));
            }
        }
    }

    #[test]
    fn a_failed_cargo_build_is_not_retried() {
        let mut builds = Vec::new();
        assert!(
            build_with_retry(
                |invalidate| {
                    builds.push(invalidate);
                    Err("cargo failed".into())
                },
                || panic!("a failed build must not be validated")
            )
            .is_err()
        );
        assert_eq!(builds, [false]);
    }
}
