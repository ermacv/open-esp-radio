//! Validate Cargo's cached runtime link against the linker's actual inputs.

use crate::Result;
use oer_build_image_checks::linker::strict::{
    PARTS, PLACEMENT, Placement, SPEC_ENV, SPEC_FILE, Spec,
};
use oer_os_files::{FileSystem, Kind};
use oer_os_process::Program;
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
        isr_stacks: spec.isr_stacks.clone(),
        stacks: spec.stacks.clone(),
        stack_margin_percent: spec.stack_margin_percent,
        isr_stack_guard: spec.isr_stack_guard,
        stack_guard: spec.stack_guard,
        installed_traps: spec.installed_traps.clone(),
        stack_reviews: spec.stack_reviews.clone(),
        hot: spec.hot,
    };
    let path = std::path::absolute(output.join(SPEC_FILE))?;
    crate::write_over(fs, &path, toml::to_string(&analysis)?.as_bytes())?;
    // Only an image without an interrupt contract has known empty results
    // before Cargo runs, and its link writes no parts. A reused strict link
    // must keep its original record.
    if !interrupts {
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

/// The placement record and parts of the runtime link the last build of
/// an output left there, read before the build empties it: what a link
/// Cargo reports Fresh, which runs no linker, is validated against.
pub(crate) struct PreviousLink {
    placement: Vec<u8>,
    /// Each of [`PARTS`], in its order.
    parts: Vec<Vec<u8>>,
}

/// The runtime link the last build left in `output` in `fs`; none when the
/// output lacks its record or one of its parts.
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
    let mut parts = Vec::new();
    for part in PARTS {
        let Some(bytes) = read(part)? else {
            return Ok(None);
        };
        parts.push(bytes);
    }
    Ok(Some(PreviousLink { placement, parts }))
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
/// `linker`; if so, `previous`'s record and parts are restored into
/// `output`.
pub(crate) fn restore_if_matching(
    fs: &dyn FileSystem,
    output: &Path,
    previous: Option<&PreviousLink>,
    elf: &Path,
    specification: &Path,
    linker: &Path,
) -> Result<bool> {
    // A linker run writes its record and parts into the output. Cargo
    // Fresh runs no linker and leaves them absent: validate the record the
    // last build left, read before the output was emptied, and restore it
    // with its exact parts.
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
    let selects = PARTS
        .into_iter()
        .zip(&link.parts)
        .find(|(part, _)| *part == oer_build_chip_render::parts::LINK)
        .is_some_and(|(_, bytes)| placement.selected_by(bytes));
    if !selects {
        return Ok(false);
    }
    if restore {
        for (part, bytes) in PARTS.into_iter().zip(&link.parts) {
            crate::write_over(fs, &output.join(part), bytes)?;
        }
        crate::write_over(fs, &output.join(PLACEMENT), &link.placement)?;
    }
    Ok(true)
}

/// The parts the image linker writes for `placement`, as a test holds
/// them: an image's part, and a link's part that selects its sections.
#[cfg(test)]
pub(crate) fn parts_of(placement: &Placement) -> [String; 2] {
    let strict = placement.strict();
    let link = [strict.code, strict.constants, strict.data, strict.zeroed]
        .into_iter()
        .flatten()
        .map(|selected| format!("    \"{}\"(\"{}\");\n", selected.file, selected.section))
        .collect();
    ["/* the image's part */\n".into(), link]
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_build_image_checks::linker::strict::Fingerprint;
    use oer_os_files::Memory;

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
            isr_stacks: Vec::new(),
            stacks: Vec::new(),
            stack_margin_percent: None,
            isr_stack_guard: oer_build_chip_profile::policy::StackGuard::Placed,
            stack_guard: oer_build_chip_profile::policy::StackGuard::Placed,
            hot: None,
            installed_traps: Vec::new(),
            stack_reviews: Vec::new(),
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
        for file in PARTS.into_iter().chain([PLACEMENT]) {
            assert_eq!(fs.kind(&root.join(file)).unwrap(), None);
            fs.put(&root.join(file), b"preserved").unwrap();
        }
        configure(&fs, &mut command, &spec, root, true).unwrap();
        for file in PARTS.into_iter().chain([PLACEMENT]) {
            assert_eq!(fs.read(&root.join(file)).unwrap(), b"preserved");
        }
        // Without an interrupt contract the link writes no parts: only the
        // empty record is known before it.
        configure(&fs, &mut command, &spec, root, false).unwrap();
        for part in PARTS {
            assert_eq!(fs.read(&root.join(part)).unwrap(), b"preserved");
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
    fn reused_elf_keeps_its_nonempty_selection_and_parts_in_the_new_bundle() {
        use oer_build_image_checks::linker::strict::{Fill, PlacedFunction, PlacedObject};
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
        let digest = oer_os_files::sha256_bytes(b"unchanged");
        let placed = Placement {
            isr_stacks: Vec::new(),
            stacks: Vec::new(),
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
        // A record without each of its parts is not reused.
        for (part, text) in PARTS.into_iter().zip(parts_of(&placed)) {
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
            fs.put(&published.join(part), text.as_bytes()).unwrap();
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
        for (part, text) in PARTS.into_iter().zip(parts_of(&placed)) {
            assert_eq!(fs.read(&output.join(part)).unwrap(), text.as_bytes());
        }
        assert!(parts_of(&placed)[1].contains(".bss.cell"));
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
