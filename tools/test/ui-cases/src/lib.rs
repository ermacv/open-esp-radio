//! Runs the cases of a crate that must not compile.
//!
//! Each case `tests/ui/<case>.rs`, or `tests/chip-ui/<case>.rs` for the chip's target, is one
//! twin file: as written it must compile; with `--cfg ui_reject` it must fail, and every rejected
//! line names its expected error in a marker: a code, `// ui-error: E0499`, or for an
//! error rustc reports without one its exact message,
//! `// ui-error: lifetime may not live long enough`. The error's primary
//! location must be the marker's line; a marker on another line names the
//! offset explicitly, `// ui-error@-1: E0185`. An error rustc locates only
//! outside the case, such as a failed const evaluation, is marked
//! `// ui-error@outside: E0080: <its whole message>`: the code and message
//! then name it, as no line can. Each marker names one error and each error has its marker.
//!
//! cargo builds the libraries that a case may name once, into one build directory for the suites
//! of all crates, which stays between runs; rustc then checks each case twice, straight from its
//! checked-in file and as metadata alone. Of the compiler's words nothing is kept in the tree.
//! What only generated code refuses is no case of a suite: an example beside the type says it, or a
//! program over [`Libraries`].
//!
//! `ui_reject` needs no check-cfg registration: case files are no target of
//! any ordinary build, and the runner silences the warnings of both twins.
#![expect(
    clippy::panic,
    clippy::expect_used,
    reason = "a test runner reports a broken case by panicking with its name"
)]
#![forbid(unsafe_code)]

use std::path::Path;

mod artifacts;
mod build_in;
pub use build_in::BuildIn;
mod markers;
mod program;
pub use program::Libraries;
mod suite;
use suite::Suite;

/// Checks every case of `tests/ui` of the crate at `manifest_dir`, for the host.
///
/// `target_tmpdir` receives what the compilers write; an integration test, `tests/ui.rs`, passes
/// `env!("CARGO_TARGET_TMPDIR")`. `features` names the crate's features that this build may have
/// and whether it has each, `("test-support", cfg!(feature = "test-support"))`: the libraries are
/// built with those.
///
/// # Panics
///
/// With every failed case and what is wrong with it.
pub fn run(manifest_dir: &str, target_tmpdir: &str, features: &[(&str, bool)]) {
    Suite::host(Path::new(manifest_dir), Path::new(target_tmpdir), features).run();
}

/// Checks every case of `tests/chip-ui` of the crate at `manifest_dir`, for `target`, over
/// `packages`, each with its chip feature where it names one.
///
/// # Panics
///
/// As [`run`].
pub fn run_chip(
    manifest_dir: &str,
    target_tmpdir: &str,
    target: &str,
    packages: &[(&str, Option<&str>)],
) {
    Suite::chip(
        Path::new(manifest_dir),
        Path::new(target_tmpdir),
        target,
        packages,
    )
    .run();
}
