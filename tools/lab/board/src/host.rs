//! What this host could not be asked: a read of its device tree (sysfs,
//! `/dev`, the ESP-IDF tools) or an enumeration of its serial ports that
//! failed for another reason than the absence the read asks about.
//!
//! Each is a refusal ([`Unreadable`]) that names what could not be read and
//! the next step. Where the absence of a file is the fact asked (a port
//! that carries nothing has no `device` link), the read answers it
//! ([`present`]); every other failure, absence included where the file
//! must exist, is the refusal. Nothing is switched or reset on it.

use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

use oer_tools_os_durable::FileSystem;

/// A read of the host that failed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Unreadable {
    /// The file, directory or link at `path` could not be read.
    Path { path: PathBuf, error: String },
    /// The host's serial ports could not be enumerated.
    Ports(String),
}

impl Unreadable {
    /// The failure of reading `path`.
    pub(crate) fn path(path: &Path, error: &io::Error) -> Self {
        Self::Path {
            path: path.to_owned(),
            error: error.to_string(),
        }
    }

    /// What the stand's owner changes so the read succeeds.
    pub fn fix(&self) -> &'static str {
        match self {
            Self::Path { .. } => {
                "make it readable to the stand's user (sysfs and /dev mounted, the user in the \
                 stand's group), then ask again"
            }
            Self::Ports(_) => {
                "mend the host's serial port enumeration (udev and /sys/class/tty readable to \
                 the stand's user), then ask again"
            }
        }
    }

    /// What could not be read, without the next step.
    pub fn cause(&self) -> Cause<'_> {
        Cause(self)
    }
}

/// What an [`Unreadable`] could not read, without the next step.
pub struct Cause<'a>(&'a Unreadable);

impl std::fmt::Display for Cause<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Unreadable::Path { path, error } => {
                write!(formatter, "{} could not be read: {error}", path.display())
            }
            Unreadable::Ports(error) => {
                write!(
                    formatter,
                    "the host's serial ports could not be enumerated: {error}"
                )
            }
        }
    }
}

/// The cause and the next step.
impl std::fmt::Display for Unreadable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}; {}", self.cause(), self.fix())
    }
}

impl std::error::Error for Unreadable {}

/// `read` of `path`, absent (`None`) where the file does not exist: for a
/// read whose absence is the fact asked.
pub(crate) fn present<T>(path: &Path, read: io::Result<T>) -> Result<Option<T>, Unreadable> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Unreadable::path(path, &error)),
    }
}

/// `read` of `path`, which must exist.
pub(crate) fn required<T>(path: &Path, read: io::Result<T>) -> Result<T, Unreadable> {
    read.map_err(|error| Unreadable::path(path, &error))
}

/// The names in the directory at `path` of `fs`, in `fs`'s order.
pub(crate) fn entries(fs: &dyn FileSystem, path: &Path) -> Result<Vec<OsString>, Unreadable> {
    fs.read_dir(path)
        .map_err(|error| Unreadable::path(path, &error))
}

/// The names in the directory at `path` of `fs`, absent where it does not
/// exist.
pub(crate) fn entries_if_present(
    fs: &dyn FileSystem,
    path: &Path,
) -> Result<Option<Vec<OsString>>, Unreadable> {
    present(path, fs.read_dir(path))
}

/// A file system held by a value that is shown (`Debug`) or copied
/// (`Clone`): it shows as its name.
#[derive(Clone)]
pub(crate) struct Files(pub(crate) std::sync::Arc<dyn FileSystem>);

impl std::fmt::Debug for Files {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FileSystem")
    }
}

/// The trimmed text of the file at `path` of `fs`, absent where it does
/// not exist.
pub(crate) fn text_if_present(
    fs: &dyn FileSystem,
    path: &Path,
) -> Result<Option<String>, Unreadable> {
    present(path, fs.read(path).and_then(utf8))?
        .map(|text| text.trim().to_owned())
        .map_or(Ok(None), |text| Ok(Some(text)))
}

/// The trimmed text of the file at `path` of `fs`, which must exist.
pub(crate) fn text(fs: &dyn FileSystem, path: &Path) -> Result<String, Unreadable> {
    required(path, fs.read(path).and_then(utf8)).map(|text| text.trim().to_owned())
}

/// `bytes` as text, refused as `std::fs::read_to_string` refuses it.
fn utf8(bytes: Vec<u8>) -> io::Result<String> {
    String::from_utf8(bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "stream did not contain valid UTF-8",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_os_durable::Memory;

    #[test]
    fn absence_is_an_answer_only_where_it_is_asked() {
        let fs = Memory::new();
        let missing = Path::new("/root/missing");
        assert_eq!(entries_if_present(&fs, missing).unwrap(), None);
        assert_eq!(text_if_present(&fs, missing).unwrap(), None);
        let error = entries(&fs, missing).unwrap_err();
        assert!(
            matches!(&error, Unreadable::Path { path, .. } if path == missing),
            "{error:?}"
        );
    }

    #[test]
    fn what_cannot_be_read_is_the_refusal_with_its_path_and_next_step() {
        let fs = Memory::new();
        // A file where a directory is read, a directory where a file is read,
        // a link to itself and text that is not UTF-8: failures other than
        // absence.
        let file = Path::new("/root/file");
        fs.put(file, b"").unwrap();
        let directory = Path::new("/root/directory");
        fs.create_dir(directory).unwrap();
        let looping = Path::new("/root/loop");
        fs.symlink(looping, looping).unwrap();
        let binary = Path::new("/root/binary");
        fs.put(binary, &[0xff]).unwrap();
        for (error, path) in [
            (entries_if_present(&fs, file).map(drop).unwrap_err(), file),
            (entries(&fs, looping).map(drop).unwrap_err(), looping),
            (text_if_present(&fs, directory).unwrap_err(), directory),
            (text_if_present(&fs, binary).unwrap_err(), binary),
        ] {
            assert!(
                matches!(&error, Unreadable::Path { path: read, .. } if read == path),
                "{error:?}"
            );
            let text = error.to_string();
            assert!(text.contains("could not be read"), "{text}");
            assert!(text.ends_with("then ask again"), "{text}");
            assert!(!error.cause().to_string().contains("ask again"));
        }
    }

    #[test]
    fn a_directory_s_names_come_in_the_file_system_s_order() {
        let fs = Memory::new();
        fs.put(Path::new("/d/b"), b"").unwrap();
        fs.put(Path::new("/d/a"), b" text \n").unwrap();
        assert_eq!(entries(&fs, Path::new("/d")).unwrap(), ["a", "b"]);
        assert_eq!(
            text_if_present(&fs, Path::new("/d/a")).unwrap().as_deref(),
            Some("text")
        );
    }
}
