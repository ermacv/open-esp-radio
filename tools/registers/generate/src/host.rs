//! The generator's reach of the host: `rustfmt` over memory files, and
//! the plain write of the outputs through the file system its caller
//! passes.
use crate::Result;
use oer_tools_os_durable::{Creation, FileSystem, Kind, NEW_FILE_MODE};
use oer_tools_os_process::deadline::Deadline;
use std::time::{Duration, Instant};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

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
/// end within `limit` of its spawn. Its input, output and diagnostics are memory files,
/// so no pipe can fill and no reader thread is needed.
pub(crate) fn format(
    parent: oer_tools_os_process::Parent,
    source: &str,
    edition: &str,
    limit: Duration,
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
    let status = child.wait_until(Deadline::after(Instant::now(), limit))?;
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

/// Write `contents` to the file `path` in `fs`: the file there cut to
/// nothing and written, keeping its mode, or a new one at
/// [`NEW_FILE_MODE`] less the umask. A plain write: no temporary, rename
/// or sync.
pub(crate) fn write(fs: &dyn FileSystem, path: &Path, contents: &str) -> std::io::Result<()> {
    let mut file = match fs.open_append(path, Creation::Existing) {
        Ok(mut file) => {
            file.set_len(0)?;
            file
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs.create_new(path, NEW_FILE_MODE)?
        }
        Err(error) => return Err(error),
    };
    file.write_all(contents.as_bytes())
}

/// Write `outputs` in `fs`, in order, or with `check` compare them with
/// the files as they are. The outputs live in git and are rendered whole:
/// a file a refused write leaves partly written shows in `git diff`, and
/// the next run writes it again. A refusal names its file and the outputs
/// written before it.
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
    for (written, (path, contents)) in outputs.iter().enumerate() {
        oer_tools_os_process::check_cancelled()?;
        if is_link(fs, path) {
            return Err(format!(
                "publication destination became a symlink: {} ({written} outputs written before it)",
                path.display()
            )
            .into());
        }
        write(fs, path, contents).map_err(|error| {
            format!(
                "write {}: {error} ({written} outputs written before it)",
                path.display()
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
    fn a_check_writes_nothing_and_names_each_output_that_differs_or_is_missing() {
        let fs = Memory::new();
        let (a, b) = (PathBuf::from("/out/a"), PathBuf::from("/out/b"));
        fs.put(&a, b"same").unwrap();
        publish(&fs, &[(&a, "same".into())], true).unwrap();
        let error = publish(&fs, &[(&a, "same".into()), (&b, "new".into())], true)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("/out/b") && !error.contains("/out/a"),
            "{error}"
        );
        fs.put(&b, b"old").unwrap();
        let error = publish(&fs, &[(&a, "other".into()), (&b, "new".into())], true)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("/out/a") && error.contains("/out/b"),
            "{error}"
        );
        assert_eq!(
            (text(&fs, &a), text(&fs, &b)),
            ("same".into(), "old".into())
        );
        assert_eq!(names(&fs, Path::new("/out")), ["a", "b"]);
    }

    #[test]
    fn a_publication_writes_every_output() {
        let fs = Memory::new();
        let (a, b) = (PathBuf::from("/out/a.rs"), PathBuf::from("/out/b.x"));
        fs.put(&a, b"an older and longer text").unwrap();
        fs.set_mode(&a, 0o600).unwrap();
        publish(&fs, &[(&a, "new a".into()), (&b, "new b".into())], false).unwrap();
        assert_eq!(text(&fs, &a), "new a");
        assert_eq!(text(&fs, &b), "new b");
        // An existing file keeps its mode; a new one is made at the
        // ordinary mode less the umask.
        assert_eq!(fs.metadata(&a).unwrap().mode & 0o777, 0o600);
        assert_eq!(
            fs.metadata(&b).unwrap().mode & 0o777,
            NEW_FILE_MODE & !oer_tools_os_durable::UMASK
        );
        assert_eq!(names(&fs, Path::new("/out")), ["a.rs", "b.x"]);
    }

    #[test]
    fn a_refused_write_names_its_file_and_the_outputs_written_before_it() {
        let fs = Memory::new();
        let (a, b) = (PathBuf::from("/out/a"), PathBuf::from("/out/b"));
        fs.put(&a, b"old a").unwrap();
        let outputs = [(&a, "new a".into()), (&b, "new b".into())];
        // The second output's file cannot be made.
        fs.fail_after(Operation::CreateNew, 0, Fault::Refuse(Errno::IO));
        let error = publish(&fs, &outputs, false).unwrap_err().to_string();
        fs.heal();
        assert!(
            error.contains("write /out/b") && error.contains("1 outputs written before it"),
            "{error}"
        );
        assert_eq!(text(&fs, &a), "new a");
        assert_eq!(fs.kind(&b).unwrap(), None);
        // A missing directory refuses the first output.
        let missing = PathBuf::from("/missing/c");
        let error = publish(&fs, &[(&missing, "c".into())], false)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("write /missing/c") && error.contains("0 outputs written before it"),
            "{error}"
        );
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
