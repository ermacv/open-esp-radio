//! Validate Cargo's cached runtime link against the linker's actual inputs.

use crate::Result;
use oer_tools_image_checks::linker::strict::{
    FRAGMENTS, PLACEMENT, Placement, SPEC_ENV, SPEC_FILE, Spec,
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
        harts: spec.harts.clone(),
        irq_stacks: spec.irq_stacks.clone(),
        task_stacks: spec.task_stacks.clone(),
        stack_margin_percent: spec.stack_margin_percent,
        irq_stack_guard: spec.irq_stack_guard,
        task_stack_guard: spec.task_stack_guard,
        installed_traps: spec.installed_traps.clone(),
        hot: spec.hot,
    };
    let path = std::path::absolute(output.join(SPEC_FILE))?;
    crate::write_over(fs, &path, toml::to_string(&analysis)?.as_bytes())?;
    // Only an image without an interrupt contract has known empty results
    // before Cargo runs. A reused strict link must keep its original record.
    if !interrupts {
        for fragment in FRAGMENTS {
            crate::write_over(fs, &output.join(fragment), b"")?;
        }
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

/// The placement record and fragments of the runtime link the last build of
/// an output left there, read before the build empties it: what a link
/// Cargo reports Fresh, which runs no linker, is validated against.
pub(crate) struct PreviousLink {
    placement: Vec<u8>,
    /// Each of [`FRAGMENTS`], in its order.
    fragments: Vec<Vec<u8>>,
}

/// The runtime link the last build left in `output` in `fs`; none when the
/// output lacks its record or one of its fragments.
pub(crate) fn previous_link(fs: &dyn FileSystem, output: &Path) -> Result<Option<PreviousLink>> {
    let read = |file: &str| -> Result<Option<Vec<u8>>> {
        let path = output.join(file);
        match fs.read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("{}: {error}", path.display()).into()),
        }
    };
    let Some(placement) = read(PLACEMENT)? else {
        return Ok(None);
    };
    let mut fragments = Vec::new();
    for fragment in FRAGMENTS {
        let Some(bytes) = read(fragment)? else {
            return Ok(None);
        };
        fragments.push(bytes);
    }
    Ok(Some(PreviousLink {
        placement,
        fragments,
    }))
}

/// Build the runtime with `build`, then validate its link in `output` in
/// `fs` ([`restore_if_matching`] against `previous`); a link that does not
/// match is built once more after its package is invalidated.
pub(crate) fn build_reusing(
    fs: &dyn FileSystem,
    build: impl FnMut(bool) -> Result<()>,
    output: &Path,
    previous: Option<&PreviousLink>,
    elf: &Path,
    specification: &Path,
    linker: &Path,
) -> Result<()> {
    build_with_retry(build, || {
        restore_if_matching(fs, output, previous, elf, specification, linker)
    })
}

/// Whether the runtime link that `output` records in `fs` (where a linker
/// run wrote one), else `previous`, is the one of `elf`, `specification` and
/// `linker`; if so, `previous`'s record and fragment are restored into
/// `output`.
pub(crate) fn restore_if_matching(
    fs: &dyn FileSystem,
    output: &Path,
    previous: Option<&PreviousLink>,
    elf: &Path,
    specification: &Path,
    linker: &Path,
) -> Result<bool> {
    // A linker run writes its record and fragments into the output. Cargo
    // Fresh runs no linker and leaves them absent: validate the record the
    // last build left, read before the output was emptied, and restore it
    // with its exact fragments.
    let written;
    let (link, restore) = if matches!(fs.kind(&output.join(PLACEMENT)), Ok(Some(Kind::File))) {
        let Some(link) = previous_link(fs, output)? else {
            return Ok(false);
        };
        written = link;
        (&written, false)
    } else {
        match previous {
            Some(previous) => (previous, true),
            None => return Ok(false),
        }
    };
    let placement: Placement = match std::str::from_utf8(&link.placement)
        .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { error.into() })
        .and_then(|text| toml::from_str(text).map_err(Into::into))
    {
        Ok(placement) => placement,
        Err(error) => {
            eprintln!("runtime placement record cannot validate the link: {error}");
            return Ok(false);
        }
    };
    let Some(fingerprint) = &placement.fingerprint else {
        return Ok(false);
    };
    if !fingerprint.matches(fs, elf, specification, linker)? {
        return Ok(false);
    }
    if link
        .fragments
        .iter()
        .zip(placement.fragments())
        .any(|(written, expected)| *written != expected.as_bytes())
    {
        return Ok(false);
    }
    if restore {
        for (fragment, bytes) in FRAGMENTS.into_iter().zip(&link.fragments) {
            crate::write_over(fs, &output.join(fragment), bytes)?;
        }
        crate::write_over(fs, &output.join(PLACEMENT), &link.placement)?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_image_checks::linker::strict::Fingerprint;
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
            harts: Vec::new(),
            irq_stacks: Vec::new(),
            task_stacks: Vec::new(),
            stack_margin_percent: None,
            irq_stack_guard: oer_tools_chip_profile::policy::StackGuard::Placed,
            task_stack_guard: oer_tools_chip_profile::policy::StackGuard::Placed,
            hot: None,
            installed_traps: Vec::new(),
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
        for file in FRAGMENTS.into_iter().chain([PLACEMENT]) {
            assert_eq!(fs.kind(&root.join(file)).unwrap(), None);
            fs.put(&root.join(file), b"preserved").unwrap();
        }
        configure(&fs, &mut command, &spec, root, true).unwrap();
        for file in FRAGMENTS.into_iter().chain([PLACEMENT]) {
            assert_eq!(fs.read(&root.join(file)).unwrap(), b"preserved");
        }
        configure(&fs, &mut command, &spec, root, false).unwrap();
        for fragment in FRAGMENTS {
            assert_eq!(fs.read(&root.join(fragment)).unwrap(), b"");
        }
        assert!(Placement::read(&fs, root).unwrap().functions.is_empty());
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
    fn reused_elf_keeps_its_nonempty_selection_and_fragments_in_the_new_bundle() {
        use oer_tools_image_checks::linker::strict::{Fill, PlacedFunction, PlacedObject};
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
            objects: vec![PlacedObject {
                file: "input.o".into(),
                section: ".bss.cell".into(),
                section_index: 2,
                fill: Fill::Zero,
                section_bytes: 4,
                symbols: vec!["cell".into()],
                reached_by: vec!["strict".into()],
            }],
            unplaced: Vec::new(),
            fingerprint: Some(Fingerprint {
                elf_sha256: digest.clone(),
                linker_sha256: digest.clone(),
                inputs: [(specification.clone(), digest)].into(),
            }),
        };
        let text = toml::to_string(&placed).unwrap();
        // No published record yet: nothing to reuse.
        assert!(
            !restore_if_matching(
                &fs,
                &output,
                previous_link(&fs, &published).unwrap().as_ref(),
                &elf,
                &specification,
                &linker
            )
            .unwrap()
        );
        fs.put(&published.join(PLACEMENT), text.as_bytes()).unwrap();
        // A record without each of its fragments is not reused.
        for (fragment, text) in FRAGMENTS.into_iter().zip(placed.fragments()) {
            assert!(
                !restore_if_matching(
                    &fs,
                    &output,
                    previous_link(&fs, &published).unwrap().as_ref(),
                    &elf,
                    &specification,
                    &linker
                )
                .unwrap()
            );
            fs.put(&published.join(fragment), text.as_bytes()).unwrap();
        }
        assert!(
            restore_if_matching(
                &fs,
                &output,
                previous_link(&fs, &published).unwrap().as_ref(),
                &elf,
                &specification,
                &linker
            )
            .unwrap()
        );
        assert_eq!(fs.read(&output.join(PLACEMENT)).unwrap(), text.as_bytes());
        for (fragment, text) in FRAGMENTS.into_iter().zip(placed.fragments()) {
            assert_eq!(fs.read(&output.join(fragment)).unwrap(), text.as_bytes());
        }
        assert!(placed.fragments()[3].contains(".bss.cell"));
        assert_eq!(
            Placement::read(&fs, &output).unwrap().functions[0].other_symbols,
            ["neighbour"]
        );
        // Another ELF, another linker, a gone input or another
        // specification does not match.
        fs.put(&elf, b"another build").unwrap();
        assert!(
            !restore_if_matching(
                &fs,
                &output,
                previous_link(&fs, &published).unwrap().as_ref(),
                &elf,
                &specification,
                &linker
            )
            .unwrap()
        );
        fs.put(&elf, b"unchanged").unwrap();
        fs.put(&linker, b"another linker").unwrap();
        assert!(
            !restore_if_matching(
                &fs,
                &output,
                previous_link(&fs, &published).unwrap().as_ref(),
                &elf,
                &specification,
                &linker
            )
            .unwrap()
        );
        fs.put(&linker, b"unchanged").unwrap();
        fs.remove_file(&specification).unwrap();
        assert!(
            !restore_if_matching(
                &fs,
                &output,
                previous_link(&fs, &published).unwrap().as_ref(),
                &elf,
                &specification,
                &linker
            )
            .unwrap()
        );
        fs.put(&specification, b"unchanged").unwrap();
        assert!(
            !restore_if_matching(
                &fs,
                &output,
                previous_link(&fs, &published).unwrap().as_ref(),
                &elf,
                &root.join("other"),
                &linker
            )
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
