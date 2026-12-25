//! What a cargo build made, read from its JSON messages.
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
};

/// The libraries that a program may name and where rustc finds what they stand on.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Artifacts {
    /// By crate name, the file of each library built for the target. A name that two builds share
    /// is left out: a program that uses it does not build.
    externs: BTreeMap<String, PathBuf>,
    /// The directories of every artifact, proc macros included.
    directories: BTreeSet<PathBuf>,
}

impl Artifacts {
    /// Those in cargo's messages `stdout`: the files ending in `extension` below a directory
    /// named by the target `triple`.
    pub(crate) fn read(stdout: &[u8], triple: &str, extension: &str) -> Self {
        let mut files: BTreeMap<String, BTreeSet<PathBuf>> = BTreeMap::new();
        let mut directories = BTreeSet::new();
        for message in messages(stdout) {
            if field(&message, "reason").as_str() != Some("compiler-artifact") {
                continue;
            }
            let target = field(&message, "target");
            let Some(name) = field(target, "name").as_str() else {
                continue;
            };
            let paths = field(&message, "filenames")
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(Path::new);
            for path in paths {
                if let Some(directory) = path.parent() {
                    directories.insert(directory.to_owned());
                }
                if path.extension().is_some_and(|its| its == extension)
                    && path.components().any(|part| part.as_os_str() == triple)
                {
                    files
                        .entry(name.replace('-', "_"))
                        .or_default()
                        .insert(path.to_owned());
                }
            }
        }
        let externs = files
            .into_iter()
            .filter(|(_, paths)| paths.len() == 1)
            .filter_map(|(name, paths)| Some((name, paths.into_iter().next()?)))
            .collect();
        Self {
            externs,
            directories,
        }
    }

    /// Whether cargo named no library.
    pub(crate) fn is_empty(&self) -> bool {
        self.externs.is_empty()
    }

    /// Give `rustc` the libraries.
    pub(crate) fn give(&self, rustc: &mut Command) {
        for (name, path) in &self.externs {
            rustc
                .arg("--extern")
                .arg(format!("{name}={}", path.display()));
        }
        for directory in &self.directories {
            rustc
                .arg("-L")
                .arg(format!("dependency={}", directory.display()));
        }
    }
}

/// The JSON values of `lines`, a line each; a line that holds none is left out.
pub(crate) fn messages(lines: &[u8]) -> impl Iterator<Item = Value> {
    lines
        .split(|octet| *octet == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
}

/// The field `name` of `value`, null where it has none.
pub(crate) fn field<'v>(value: &'v Value, name: &str) -> &'v Value {
    value.get(name).unwrap_or(&Value::Null)
}

/// The triple of the host, as the pinned rustc of the tree at `root` names it.
pub(crate) fn host(root: &Path) -> String {
    let version = Command::new("rustc")
        .current_dir(root)
        .arg("-vV")
        .output()
        .expect("the pinned rustc runs");
    assert!(version.status.success(), "rustc -vV");
    String::from_utf8_lossy(&version.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .expect("rustc names its host")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_of_the_target_is_named_and_every_directory_is_searched() {
        let stdout = br#"{"reason":"compiler-artifact","target":{"name":"oer-portable-machine-mmio"},"filenames":["/b/x86_64-unknown-linux-gnu/debug/deps/liboer_portable_machine_mmio-1.rlib","/b/x86_64-unknown-linux-gnu/debug/deps/liboer_portable_machine_mmio-1.rmeta"]}
{"reason":"compiler-artifact","target":{"name":"bytemuck_derive"},"filenames":["/b/debug/deps/libbytemuck_derive-2.so"]}
{"reason":"compiler-artifact","target":{"name":"twice"},"filenames":["/b/x86_64-unknown-linux-gnu/debug/deps/libtwice-1.rlib"]}
{"reason":"compiler-artifact","target":{"name":"twice"},"filenames":["/b/x86_64-unknown-linux-gnu/debug/deps/libtwice-2.rlib"]}
{"reason":"build-script-executed","target":{"name":"other"}}
not json
{"reason":"build-finished","success":true}
"#;
        let read = Artifacts::read(stdout, "x86_64-unknown-linux-gnu", "rlib");
        assert_eq!(
            read.externs,
            BTreeMap::from([(
                "oer_portable_machine_mmio".to_owned(),
                PathBuf::from(
                    "/b/x86_64-unknown-linux-gnu/debug/deps/liboer_portable_machine_mmio-1.rlib"
                )
            )])
        );
        assert_eq!(
            read.directories,
            BTreeSet::from([
                PathBuf::from("/b/debug/deps"),
                PathBuf::from("/b/x86_64-unknown-linux-gnu/debug/deps"),
            ])
        );
        assert!(Artifacts::read(stdout, "riscv32imafc-unknown-none-elf", "rlib").is_empty());
    }
}
