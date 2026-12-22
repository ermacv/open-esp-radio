//! A board of the stand: what the stand adds to a board plugged into this
//! computer (`oer-board-device`). The hub port that powers it (`hub`), that
//! port's power (`power`), and the stand file's board with every operation on
//! it (`stand`): its ladder of resets, its writes, its console and its
//! examination. What the stand file says of a board's ways back is the stand
//! model's (`oer_tools_lab_model::rom`). Only the LAB service
//! (`oer-tools-lab-service`), the one owner of the stand's hardware, runs
//! these operations.
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(
    clippy::arithmetic_side_effects,
    reason = "host tool: the ban covers the code an image reaches"
)]

pub mod hub;
pub mod power;
pub mod stand;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
