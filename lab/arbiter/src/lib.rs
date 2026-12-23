//! The scheduling of the single physical stand, for the LAB service that
//! owns it (`oer-lab-service`).
//!
//! Every request claims the boards, fixtures and air it needs. Requests wait
//! in one queue, ordered by their owners' balances; leases on disjoint
//! resources run in parallel ([`scheduler`]). A stateful resource is granted
//! only once its driver confirmed an end state ([`readiness`]). The
//! service's state, the lease history and the board journal live in one
//! directory ([`Arbiter`], the stand model's `paths::arbiter`).
#![expect(
    clippy::cast_possible_truncation,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::cast_possible_wrap,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::arithmetic_side_effects,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the sites are the host line's debt"
)]
#![forbid(unsafe_code)]

pub mod journal;

pub mod balance;
mod estimate;
pub mod health;
pub mod history;
pub mod import;

pub mod maintenance;
pub mod preempt;
pub mod process;
mod queue;
pub mod readiness;
pub mod scheduler;
pub mod state;
mod status;
mod store;

pub use balance::HARD_LIMIT;
pub use estimate::{DEFAULT_ESTIMATE, EstimateSource, estimate, parse_duration};
pub use state::Priority;
pub use store::Arbiter;

pub type Result<T> = oer_os_process::Result<T>;
