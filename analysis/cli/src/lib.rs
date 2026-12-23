//! The `blobray` command line: its grammar and run ([`door`]), and its JSON
//! wire documents and renderers.
#![expect(
    clippy::cast_possible_wrap,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::match_wildcard_for_single_variants,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::let_underscore_must_use,
    reason = "the sites are the host line's debt"
)]
#![forbid(unsafe_code)]
#![expect(let_underscore_drop, reason = "the sites are the host line's debt")]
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
/// The ABI argument word a record's register number names (`x10` is word
/// 0), if it names an argument register.
fn argument_word(register: u8) -> Option<usize> {
    let register = oer_analysis_riscv_decode::Reg::of_number(register).ok()?;
    oer_analysis_riscv_model::CallAbi::RiscvInteger
        .arguments()
        .iter()
        .position(|argument| *argument == register)
}

fn register_name(register: u8) -> String {
    oer_analysis_riscv_decode::Reg::every()
        .get(usize::from(register))
        .map_or_else(
            || format!("x{register}"),
            |&register| oer_analysis_riscv_decode::register_name(register).to_owned(),
        )
}

#[cfg(test)]
mod register_tests {
    #[test]
    fn an_argument_word_is_an_argument_register_s_place_and_nothing_else() {
        assert_eq!(super::argument_word(10), Some(0));
        assert_eq!(super::argument_word(17), Some(7));
        assert_eq!(super::argument_word(9), None);
        assert_eq!(super::argument_word(18), None);
        assert_eq!(super::argument_word(40), None);
    }
}
