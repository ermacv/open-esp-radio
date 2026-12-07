//! The `blobray` command line: its grammar and run ([`door`]), and its JSON
//! wire documents and renderers.
#![expect(
    clippy::match_wildcard_for_single_variants,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_possible_wrap,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::let_underscore_must_use,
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
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "host tool: the ban covers the code an image reaches"
)]
#![expect(
    clippy::use_debug,
    clippy::print_stdout,
    clippy::print_stderr,
    let_underscore_drop,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "host tool: the rule covers the code an image reaches"
)]
pub mod access_groups;
pub mod call_arguments;
pub mod door;
pub mod jump_table;
pub mod listing;
pub mod mmio;
pub mod parameter_origins;
pub mod partial;
pub mod references;
pub mod wire;

/// The ABI name of the integer register `register`, or `x<n>` for a number
/// no register has.
fn register_name(register: u8) -> String {
    oer_tools_analysis_riscv_decode::Reg::every()
        .get(usize::from(register))
        .map_or_else(
            || format!("x{register}"),
            |&register| oer_tools_analysis_riscv_decode::register_name(register).to_owned(),
        )
}
