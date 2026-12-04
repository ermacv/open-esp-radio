//! What a test that runs a program of the pinned toolchain needs (CLAUDE.md
//! **Tests**): a build directory of its own ([`Build`]), below the one Cargo
//! gives the package's integration tests, which its drop removes, and the
//! memfds the program reads its inputs by ([`held`]), so that no input is a
//! file.
#![forbid(unsafe_code)]
#![expect(
    clippy::panic,
    clippy::expect_used,
    reason = "a test's build directory fails its test when it cannot be made or removed"
)]

use std::{
    io::Write as _,
    path::{Path, PathBuf},
};

/// What a build's drop does with its directory when its test fails.
#[derive(Clone, Copy)]
pub enum OnFailure {
    /// The directory goes, as when the test passes.
    Remove,
    /// The directory stays, so that its output can be copied over a
    /// committed fixture; the next process of this number empties it.
    Keep,
}

/// This process's own build directory `<name>-<pid>` below a package's
/// integration-test directory, which its drop removes.
pub struct Build {
    directory: PathBuf,
    on_failure: OnFailure,
}

impl Build {
    /// The build `name` below `below` (the test's `CARGO_TARGET_TMPDIR`,
    /// which Cargo sets only for the package's own integration tests),
    /// emptied first: a directory of this name is left by an ended process
    /// whose process number this one has now.
    pub fn new(below: &Path, name: &str, on_failure: OnFailure) -> Self {
        let directory = below.join(format!("{name}-{}", std::process::id()));
        if let Err(error) = std::fs::remove_dir_all(&directory)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            panic!("empty {}: {error}", directory.display());
        }
        Self {
            directory,
            on_failure,
        }
    }

    /// The directory of the case `name`, made.
    pub fn case(&self, name: &str) -> PathBuf {
        let directory = self.directory.join(name);
        std::fs::create_dir_all(&directory).expect("a case's directory is made");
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
/// `/proc/<this process>/fd/<n>`. The descriptor closes on exec, so no child
/// inherits it; it lives while the returned file does.
pub fn held(name: &str, bytes: &[u8]) -> (std::fs::File, String) {
    use std::os::fd::AsRawFd as _;
    let mut memory = std::fs::File::from(
        rustix::fs::memfd_create(name, rustix::fs::MemfdFlags::CLOEXEC).expect("a memfd"),
    );
    memory.write_all(bytes).expect("the memfd holds the bytes");
    let path = format!("/proc/{}/fd/{}", std::process::id(), memory.as_raw_fd());
    (memory, path)
}
