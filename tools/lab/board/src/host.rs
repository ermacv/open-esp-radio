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
    io,
    path::{Path, PathBuf},
};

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

/// The entries of the directory at `path`, every one read.
pub(crate) fn entries(path: &Path) -> Result<Vec<std::fs::DirEntry>, Unreadable> {
    std::fs::read_dir(path)
        .and_then(Iterator::collect)
        .map_err(|error| Unreadable::path(path, &error))
}

/// The entries of the directory at `path`, absent where it does not exist.
pub(crate) fn entries_if_present(
    path: &Path,
) -> Result<Option<Vec<std::fs::DirEntry>>, Unreadable> {
    present(path, std::fs::read_dir(path).and_then(Iterator::collect))
}

/// The trimmed text of the file at `path`, absent where it does not exist.
pub(crate) fn text_if_present(path: &Path) -> Result<Option<String>, Unreadable> {
    Ok(present(path, std::fs::read_to_string(path))?.map(|text| text.trim().to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absence_is_an_answer_only_where_it_is_asked() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("missing");
        assert_eq!(entries_if_present(&missing).unwrap().map(|e| e.len()), None);
        assert_eq!(text_if_present(&missing).unwrap(), None);
        let error = entries(&missing).unwrap_err();
        assert!(
            matches!(&error, Unreadable::Path { path, .. } if *path == missing),
            "{error:?}"
        );
    }

    #[test]
    fn what_cannot_be_read_is_the_refusal_with_its_path_and_next_step() {
        let root = tempfile::tempdir().unwrap();
        // A file where a directory is read, a directory where a file is read
        // and a link to itself: failures other than absence, as root too.
        let file = root.path().join("file");
        std::fs::write(&file, "").unwrap();
        let directory = root.path().join("directory");
        std::fs::create_dir(&directory).unwrap();
        let looping = root.path().join("loop");
        std::os::unix::fs::symlink(&looping, &looping).unwrap();
        for (error, path) in [
            (entries_if_present(&file).map(drop).unwrap_err(), &file),
            (entries(&looping).map(drop).unwrap_err(), &looping),
            (text_if_present(&directory).unwrap_err(), &directory),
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
}
