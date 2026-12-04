//! What the checks crate's toolchain tests share: the build directory of
//! this process and the memfds a program reads its inputs by
//! (`oer-tools-test-build-directory`), and the checkout's root, where every
//! program starts, so `rust-toolchain.toml` pins rustc as it pins Cargo's.

#![allow(
    dead_code,
    reason = "each test binary that includes this module uses the parts it needs"
)]

use std::path::{Path, PathBuf};

/// The checkout's root.
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

pub use oer_tools_test_build_directory::{Build, OnFailure, held};
