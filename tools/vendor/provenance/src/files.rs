//! The repository files the registry scans: a Git checkout's tracked and
//! untracked-but-not-ignored files, or every file below a directory that is
//! not a checkout.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use oer_tools_os_durable::{FileSystem, Kind};

use crate::Result;

/// Components never scanned.
const SKIPPED: [&str; 2] = ["target", ".git"];

fn skipped(path: &str) -> bool {
    path.split('/')
        .any(|component| SKIPPED.contains(&component))
}

/// The files of one tree in a file system, repository-relative.
pub struct Files<'a> {
    fs: &'a dyn FileSystem,
    root: PathBuf,
    files: BTreeSet<String>,
}

impl<'a> Files<'a> {
    /// The Git checkout at `root` when it holds `.git`, otherwise every file
    /// below `root`; Git starts under `parent`.
    pub fn load(
        parent: oer_tools_os_process::Parent,
        fs: &'a dyn FileSystem,
        root: &Path,
    ) -> Result<Self> {
        if matches!(fs.kind(&root.join(".git")), Ok(Some(_))) {
            Self::from_git(parent, fs, root)
        } else {
            Self::from_dir(fs, root)
        }
    }

    /// The files Git lists: what it prints is read by no test.
    fn from_git(
        parent: oer_tools_os_process::Parent,
        fs: &'a dyn FileSystem,
        root: &Path,
    ) -> Result<Self> {
        let list = |arguments: &[&str]| -> Result<Vec<String>> {
            let output = oer_tools_repository_checkout::git::output(parent, root, arguments)
                .map_err(|error| format!("git ls-files failed: {error}"))?;
            let listing = String::from_utf8(output)
                .map_err(|_| "git ls-files printed a non-UTF-8 path".to_owned())?;
            Ok(listing
                .split('\0')
                .filter(|path| !path.is_empty() && !skipped(path))
                .map(str::to_owned)
                .collect())
        };
        let mut files = list(&["ls-files", "-z", "--cached"])?;
        files.extend(list(&["ls-files", "-z", "--others", "--exclude-standard"])?);
        let files = files
            .into_iter()
            .filter(|path| matches!(fs.kind(&root.join(path)), Ok(Some(Kind::File))))
            .collect();
        Ok(Self {
            fs,
            root: root.to_owned(),
            files,
        })
    }

    /// Every file below `root`.
    pub fn from_dir(fs: &'a dyn FileSystem, root: &Path) -> Result<Self> {
        let mut files = BTreeSet::new();
        let mut pending = vec![PathBuf::new()];
        while let Some(relative) = pending.pop() {
            let directory = root.join(&relative);
            let entries = fs
                .read_dir(&directory)
                .map_err(|error| format!("cannot list {}: {error}", directory.display()))?;
            for entry in entries {
                let path = relative.join(entry);
                let name = path.to_string_lossy().replace('\\', "/");
                if skipped(&name) {
                    continue;
                }
                // The entry itself, as a directory listing names it: a link
                // is not followed.
                if fs
                    .symlink_metadata(&root.join(&path))
                    .map_err(|error| error.to_string())?
                    .kind
                    == Kind::Directory
                {
                    pending.push(path);
                } else {
                    files.insert(name);
                }
            }
        }
        Ok(Self {
            fs,
            root: root.to_owned(),
            files,
        })
    }

    /// Every file.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(String::as_str)
    }

    /// The files below `directory`.
    pub fn below<'b>(&'b self, directory: &'b str) -> impl Iterator<Item = &'b str> {
        let prefix = format!("{}/", directory.trim_end_matches('/'));
        self.files().filter(move |file| file.starts_with(&prefix))
    }

    /// The text of `file`.
    pub fn read(&self, file: &str) -> Result<String> {
        oer_tools_os_durable::inputs::Inputs::default()
            .read_to_string(self.fs, &self.root.join(file))
            .map_err(|error| format!("cannot read {file}: {error}").into())
    }
}
