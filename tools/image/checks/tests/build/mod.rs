//! What the checks crate's toolchain tests share: the build directory of
//! this process, which its drop removes, the memfds a program reads its
//! inputs by, and the checkout's root, where every program starts, so
//! `rust-toolchain.toml` pins rustc as it pins Cargo's.

#![allow(
    dead_code,
    reason = "each test binary that includes this module uses the parts it needs"
)]

use std::{
    io::Write as _,
    path::{Path, PathBuf},
};

/// The checkout's root.
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// What a build's drop does with its directory when its test fails.
#[derive(Clone, Copy)]
pub enum OnFailure {
    /// The directory goes, as when the test passes.
    Remove,
    /// The directory stays, so that its output can be copied over a
    /// committed fixture; the next process of this number empties it.
    Keep,
}

/// This process's own build directory `<name>-<pid>` below the one Cargo
/// gives this package's integration tests, which its drop removes.
pub struct Build {
    directory: PathBuf,
    on_failure: OnFailure,
}

impl Build {
    /// The build `name`, emptied first: a directory of this name is left by
    /// an ended process whose process number this one has now.
    pub fn new(name: &str, on_failure: OnFailure) -> Self {
        let directory =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
        if let Err(error) = std::fs::remove_dir_all(&directory) {
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
        }
        Self {
            directory,
            on_failure,
        }
    }

    /// The directory of the case `name`, made.
    pub fn case(&self, name: &str) -> PathBuf {
        let directory = self.directory.join(name);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }
}

impl Drop for Build {
    fn drop(&mut self) {
        let panicking = std::thread::panicking();
        if panicking && matches!(self.on_failure, OnFailure::Keep) {
            return;
        }
        if let Err(error) = std::fs::remove_dir_all(&self.directory)
            && error.kind() != std::io::ErrorKind::NotFound
            && !panicking
        {
            panic!("remove {}: {error}", self.directory.display());
        }
    }
}

/// `bytes` held in memory, and the path a program reads them by:
/// `/proc/<this process>/fd/<n>`. The descriptor closes on exec; it lives
/// while the returned file does.
pub fn held(name: &str, bytes: &[u8]) -> (std::fs::File, String) {
    use std::os::fd::AsRawFd as _;
    let mut memory = std::fs::File::from(
        rustix::fs::memfd_create(name, rustix::fs::MemfdFlags::CLOEXEC).unwrap(),
    );
    memory.write_all(bytes).unwrap();
    let path = format!("/proc/{}/fd/{}", std::process::id(), memory.as_raw_fd());
    (memory, path)
}
