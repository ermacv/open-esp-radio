//! The generator's reach of the host: `rustfmt` over memory files, and
//! the publication of the outputs through the file system its caller
//! passes.
use crate::Result;
use oer_tools_os_durable::{FileSystem, Kind};
use oer_tools_os_process::deadline::Deadline;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

/// The mode a temporary output is created at, until it is complete.
const TEMPORARY_MODE: u32 = 0o600;
/// The mode of a published output: readable under the ordinary repository
/// policy.
const OUTPUT_MODE: u32 = 0o644;
/// The largest formatted source the generator takes.
const MAX_SOURCE_BYTES: u64 = 128 * 1024 * 1024;

/// Whether `path` in `fs` is a symbolic link itself.
fn is_link(fs: &dyn FileSystem, path: &Path) -> bool {
    fs.symlink_metadata(path)
        .is_ok_and(|metadata| metadata.kind == Kind::Link)
}

/// `path` in `fs` with its parent canonical: an output is never written
/// through a link.
pub(crate) fn destination(fs: &dyn FileSystem, path: &Path) -> Result<PathBuf> {
    if is_link(fs, path) {
        return Err("publication destination must not be a symlink".into());
    }
    let parent = fs.canonicalize(path.parent().ok_or("output has no parent")?)?;
    Ok(parent.join(path.file_name().ok_or("output has no filename")?))
}

/// A memory file of this process, named `name` for the kernel's listing:
/// it makes no file-system entry and is gone with its last descriptor.
fn memory(name: &str) -> Result<File> {
    Ok(File::from(rustix::fs::memfd_create(
        name,
        rustix::fs::MemfdFlags::CLOEXEC,
    )?))
}

/// `source` formatted by `rustfmt`, which starts under `parent` and must
/// end by `deadline`. Its input, output and diagnostics are memory files,
/// so no pipe can fill and no reader thread is needed.
pub(crate) fn format(
    parent: oer_tools_os_process::Parent,
    source: &str,
    edition: &str,
    deadline: Deadline,
) -> Result<String> {
    let mut input = memory("rustfmt-input")?;
    input.write_all(source.as_bytes())?;
    input.seek(SeekFrom::Start(0))?;
    let mut output = memory("rustfmt-output")?;
    let mut errors = memory("rustfmt-errors")?;
    let mut command = oer_tools_os_process::Program::new("rustfmt");
    command
        .args(["--edition", edition, "--style-edition", edition])
        .stdin(input)
        .stdout(output.try_clone()?)
        .stderr(errors.try_clone()?);
    let mut child = oer_tools_os_process::owned::Child::spawn(parent, &mut command)?;
    let status = child.wait_until(deadline)?;
    if !status.success() {
        errors.seek(SeekFrom::Start(0))?;
        let mut message = String::new();
        errors.take(4096).read_to_string(&mut message)?;
        return Err(format!("rustfmt failed: {status}: {message}").into());
    }
    if output.metadata()?.len() > MAX_SOURCE_BYTES {
        return Err("generated source exceeds 128 MiB".into());
    }
    output.seek(SeekFrom::Start(0))?;
    let mut text = String::new();
    output.read_to_string(&mut text)?;
    Ok(text)
}

/// The temporary of the output `path` that is `index`th of its
/// publication: `.<file>.tmp-<pid>-<index>` beside it.
fn temporary(path: &Path, index: usize) -> Result<PathBuf> {
    let parent = path.parent().ok_or("output has no parent")?;
    let name = path.file_name().ok_or("output has no filename")?;
    Ok(parent.join(format!(
        ".{}.tmp-{}-{index}",
        name.to_string_lossy(),
        std::process::id()
    )))
}

/// Write the temporary `path` in `fs`: created at [`TEMPORARY_MODE`], its
/// bytes written and synced, then at [`OUTPUT_MODE`].
fn prepare(fs: &dyn FileSystem, path: &Path, contents: &str) -> Result<()> {
    let mut file = fs.create_new(path, TEMPORARY_MODE)?;
    file.write_all(contents.as_bytes())?;
    fs.set_mode(path, OUTPUT_MODE)?;
    file.sync_all()?;
    Ok(())
}

/// Remove the temporaries `paths` in `fs` after a refusal `error`: the
/// error itself, or with the temporaries that stay.
fn refused(
    fs: &dyn FileSystem,
    paths: &[PathBuf],
    error: Box<dyn std::error::Error + Send + Sync>,
) -> Box<dyn std::error::Error + Send + Sync> {
    let left: Vec<_> = paths
        .iter()
        .filter(|path| {
            fs.remove_file(path)
                .is_err_and(|error| error.kind() != std::io::ErrorKind::NotFound)
        })
        .map(|path| path.display().to_string())
        .collect();
    if left.is_empty() {
        error
    } else {
        format!("{error}; temporaries not removed: {}", left.join(", ")).into()
    }
}

/// Publish `outputs` in `fs`, or with `check` compare them with the files
/// as they are. Every temporary is written and synced before the first
/// rename; a refusal before that leaves the outputs as they were and
/// removes the temporaries made. Each rename is followed by its
/// directory's sync.
pub(crate) fn publish(
    fs: &dyn FileSystem,
    outputs: &[(&PathBuf, String)],
    check: bool,
) -> Result<()> {
    oer_tools_os_process::check_cancelled()?;
    if check {
        let mismatches: Vec<_> = outputs
            .iter()
            .filter(|(p, s)| fs.read(p).ok().as_deref() != Some(s.as_bytes()))
            .map(|(p, _)| p.display().to_string())
            .collect();
        if !mismatches.is_empty() {
            return Err(format!(
                "generated outputs differ or are missing: {}",
                mismatches.join(", ")
            )
            .into());
        }
        return Ok(());
    }
    let mut pending = Vec::new();
    for (index, (path, contents)) in outputs.iter().enumerate() {
        if is_link(fs, path) {
            return Err(refused(
                fs,
                &pending,
                "publication destination became a symlink".into(),
            ));
        }
        let temporary = temporary(path, index).map_err(|error| refused(fs, &pending, error))?;
        let prepared = prepare(fs, &temporary, contents);
        pending.push(temporary);
        prepared.map_err(|error| refused(fs, &pending, error))?;
    }
    oer_tools_os_process::check_cancelled().map_err(|error| refused(fs, &pending, error))?;
    for (index, ((path, _), temporary)) in outputs.iter().zip(&pending).enumerate() {
        let parent = path.parent().ok_or("output has no parent")?;
        fs.rename(temporary, path).map_err(|error| {
            refused(
                fs,
                pending.get(index..).unwrap_or_default(),
                format!("incomplete publication after {index} files: {error}").into(),
            )
        })?;
        fs.sync_directory(parent).map_err(|error| {
            refused(
                fs,
                pending.get(index.saturating_add(1)..).unwrap_or_default(),
                format!("incomplete publication after {index} files: {error}").into(),
            )
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_os_durable::{Errno, Fault, Memory, Operation};

    fn text(fs: &Memory, path: &Path) -> String {
        String::from_utf8(fs.read(path).unwrap()).unwrap()
    }

    /// The names in `directory` of `fs`, sorted.
    fn names(fs: &Memory, directory: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs
            .read_dir(directory)
            .unwrap()
            .into_iter()
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn check_and_failed_preparation_do_not_write_outputs() {
        let fs = Memory::new();
        let dir = Path::new("/out");
        let a = dir.join("a");
        let b = dir.join("missing/b");
        fs.put(&a, b"old").unwrap();
        let outputs = [(&a, "new".into()), (&b, "new".into())];
        assert!(publish(&fs, &outputs, true).is_err());
        assert_eq!(text(&fs, &a), "old");
        assert!(publish(&fs, &outputs, false).is_err());
        assert_eq!(text(&fs, &a), "old");
        assert_eq!(fs.kind(&b).unwrap(), None);
        // The temporary of `a`, made before `b` was refused, is removed.
        assert_eq!(names(&fs, dir), ["a"]);
    }

    #[test]
    fn a_check_accepts_equal_outputs_and_names_each_that_differs() {
        let fs = Memory::new();
        let (a, b) = (PathBuf::from("/out/a"), PathBuf::from("/out/b"));
        fs.put(&a, b"same").unwrap();
        fs.put(&b, b"old").unwrap();
        publish(&fs, &[(&a, "same".into())], true).unwrap();
        let error = publish(&fs, &[(&a, "same".into()), (&b, "new".into())], true)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("/out/b") && !error.contains("/out/a"),
            "{error}"
        );
    }

    #[test]
    fn a_publication_writes_every_output_at_its_mode_through_temporaries() {
        let fs = Memory::new();
        let (a, b) = (PathBuf::from("/out/a.rs"), PathBuf::from("/out/b.x"));
        fs.put(&a, b"old").unwrap();
        publish(&fs, &[(&a, "new a".into()), (&b, "new b".into())], false).unwrap();
        assert_eq!(text(&fs, &a), "new a");
        assert_eq!(text(&fs, &b), "new b");
        for path in [&a, &b] {
            assert_eq!(fs.metadata(path).unwrap().mode & 0o777, OUTPUT_MODE);
        }
        assert_eq!(names(&fs, Path::new("/out")), ["a.rs", "b.x"]);
        // Each output is renamed from its own temporary.
        assert_eq!(
            fs.asked(Operation::Rename),
            [temporary(&a, 0).unwrap(), temporary(&b, 1).unwrap()]
        );
        assert_eq!(
            temporary(&a, 1).unwrap(),
            Path::new(&format!("/out/.a.rs.tmp-{}-1", std::process::id()))
        );
    }

    #[test]
    fn a_refused_write_or_rename_leaves_no_temporary() {
        let fs = Memory::new();
        let (a, b) = (PathBuf::from("/out/a"), PathBuf::from("/out/b"));
        fs.put(&a, b"old a").unwrap();
        fs.put(&b, b"old b").unwrap();
        let outputs = [(&a, "new a".into()), (&b, "new b".into())];
        // The second temporary cannot be made: nothing is renamed.
        fs.fail_after(Operation::CreateNew, 1, Fault::Refuse(Errno::IO));
        assert!(publish(&fs, &outputs, false).is_err());
        fs.heal();
        assert_eq!(
            (text(&fs, &a), text(&fs, &b)),
            ("old a".into(), "old b".into())
        );
        assert_eq!(names(&fs, Path::new("/out")), ["a", "b"]);
        // The second temporary is made but its sync is refused: both
        // temporaries are removed and nothing is renamed.
        fs.fail_after(Operation::SyncAll, 1, Fault::Refuse(Errno::IO));
        assert!(publish(&fs, &outputs, false).is_err());
        fs.heal();
        assert_eq!(
            (text(&fs, &a), text(&fs, &b)),
            ("old a".into(), "old b".into())
        );
        assert_eq!(names(&fs, Path::new("/out")), ["a", "b"]);
        // The second rename is refused: the first output is published,
        // the second keeps its old bytes and its temporary is removed.
        fs.fail_after(Operation::Rename, 1, Fault::Refuse(Errno::IO));
        let error = publish(&fs, &outputs, false).unwrap_err().to_string();
        fs.heal();
        assert!(error.contains("after 1 files"), "{error}");
        assert_eq!(
            (text(&fs, &a), text(&fs, &b)),
            ("new a".into(), "old b".into())
        );
        assert_eq!(names(&fs, Path::new("/out")), ["a", "b"]);
    }

    #[test]
    fn a_destination_is_never_a_link_and_its_parent_is_canonical() {
        let fs = Memory::new();
        fs.put(Path::new("/real/a"), b"").unwrap();
        fs.create_symlink(Path::new("real"), Path::new("/linked"))
            .unwrap();
        assert_eq!(
            destination(&fs, Path::new("/linked/a")).unwrap(),
            Path::new("/real/a")
        );
        fs.create_symlink(Path::new("a"), Path::new("/real/b"))
            .unwrap();
        assert!(destination(&fs, Path::new("/real/b")).is_err());
        let outputs = [(&PathBuf::from("/real/b"), "new".into())];
        assert!(publish(&fs, &outputs, false).is_err());
    }
}
