//! What of ours lies on the phone. It is written before the phone is touched and
//! struck out once it is gone, so that whoever comes after a cut knows what to take
//! back, and that there is nothing else to touch.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use oer_host_os_files::FileSystem;
use serde::{Deserialize, Serialize};

use crate::Result;

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Owed {
    /// The networks of ours that the phone was offered.
    pub networks: Vec<String>,
}

impl Owed {
    /// Nothing of ours lies on the phone.
    pub fn is_nothing(&self) -> bool {
        self.networks.is_empty()
    }
}

/// Where that is written.
#[derive(Clone)]
pub struct Ledger {
    fs: Arc<dyn FileSystem>,
    path: PathBuf,
}

impl Ledger {
    pub fn at(fs: Arc<dyn FileSystem>, path: impl Into<PathBuf>) -> Self {
        Self {
            fs,
            path: path.into(),
        }
    }

    /// # Errors
    /// The file cannot be read, or is not one of ours: what lies on the phone is not known.
    pub fn read(&self) -> Result<Owed> {
        let octets = match self.fs.read(&self.path) {
            Ok(octets) => octets,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Owed::default());
            }
            Err(error) => return Err(self.failed("read", &error)),
        };
        serde_json::from_slice(&octets).map_err(|error| self.failed("read", &error))
    }

    /// Replace it whole: a cut leaves the one before.
    ///
    /// # Errors
    /// It is not written, and the one before stands.
    pub fn write(&self, owed: &Owed) -> Result<()> {
        let octets = serde_json::to_vec_pretty(owed).map_err(|error| error.to_string())?;
        let beside = self.path.with_extension("new");
        oer_host_os_files::write(
            &*self.fs,
            &beside,
            &octets,
            oer_host_os_files::NEW_FILE_MODE,
        )
        .and_then(|()| self.fs.rename(&beside, &self.path))
        .map_err(|error| self.failed("write", &error))
    }

    fn failed(&self, what: &str, error: &dyn core::fmt::Display) -> String {
        format!(
            "cannot {what} what of ours lies on the phone ({}): {error}",
            Path::display(&self.path)
        )
    }
}
