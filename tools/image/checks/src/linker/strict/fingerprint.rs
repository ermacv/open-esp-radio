//! Bind the placement record to the final ELF and every byte of its analysis.

use crate::Result;
use oer_tools_os_durable::{FileSystem, inputs::Inputs, sha256_file};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fingerprint {
    pub elf_sha256: String,
    pub linker_sha256: String,
    pub inputs: BTreeMap<PathBuf, String>,
}

impl Fingerprint {
    /// The record of `elf` linked by `linker`, both in `fs`, from `inputs`.
    pub(super) fn capture(
        fs: &dyn FileSystem,
        elf: &Path,
        linker: &Path,
        inputs: Inputs,
    ) -> Result<Self> {
        Ok(Self {
            elf_sha256: sha256_file(fs, elf)?,
            linker_sha256: sha256_file(fs, linker)?,
            inputs: inputs.into_digests(),
        })
    }

    /// A record from another specification cannot validate this build even
    /// when its own files are unchanged. Missing files invalidate the record.
    /// The files are read in `fs`.
    pub fn matches(
        &self,
        fs: &dyn FileSystem,
        elf: &Path,
        specification: &Path,
        linker: &Path,
    ) -> Result<bool> {
        if !self
            .inputs
            .contains_key(&std::path::absolute(specification)?)
        {
            return Ok(false);
        }
        for (path, expected) in std::iter::once((elf, &self.elf_sha256))
            .chain(std::iter::once((linker, &self.linker_sha256)))
            .chain(
                self.inputs
                    .iter()
                    .map(|(path, digest)| (path.as_path(), digest)),
            )
        {
            match sha256_file(fs, path) {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_bytes_match_and_each_changed_or_missing_file_invalidates() {
        let fs = oer_tools_os_durable::Memory::new();
        let directory = Path::new("/build");
        let paths: Vec<_> = [
            "final.elf",
            "linker",
            "specification",
            "chip",
            "policy",
            "base-policy",
            "summaries",
            "rom",
            "pins",
        ]
        .into_iter()
        .map(|name| directory.join(name))
        .collect();
        for path in &paths {
            fs.put(path, b"original").unwrap();
        }
        let mut inputs = Inputs::tracked();
        for path in &paths[2..] {
            inputs.read(&fs, path).unwrap();
        }
        let record = Fingerprint::capture(&fs, &paths[0], &paths[1], inputs).unwrap();
        let matches = || {
            record
                .matches(&fs, &paths[0], &paths[2], &paths[1])
                .unwrap()
        };
        assert!(matches());
        // A file written again with the same bytes does not invalidate
        // content-based reuse.
        fs.put(&paths[3], b"original").unwrap();
        assert!(matches());
        for path in &paths {
            fs.put(path, b"changed").unwrap();
            assert!(!matches(), "{}", path.display());
            fs.remove_file(path).unwrap();
            assert!(!matches(), "{}", path.display());
            fs.put(path, b"original").unwrap();
            assert!(matches());
        }
        let other_spec = directory.join("other-specification");
        fs.put(&other_spec, b"original").unwrap();
        assert!(
            !record
                .matches(&fs, &paths[0], &other_spec, &paths[1])
                .unwrap()
        );
        let text = toml::to_string(&record).unwrap();
        let record: Fingerprint = toml::from_str(&text).unwrap();
        assert!(
            record
                .matches(&fs, &paths[0], &paths[2], &paths[1])
                .unwrap()
        );
    }
}
