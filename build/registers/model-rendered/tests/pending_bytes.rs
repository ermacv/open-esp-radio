//! Radio 0 hart-local, its pending bytes held by a shared part with a hart's proof.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        clippy::expect_used,
        clippy::unwrap_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::erasing_op,
        clippy::identity_op,
        clippy::upper_case_acronyms,
        clippy::cast_possible_truncation,
        clippy::cast_lossless,
        unused,
        clippy::double_parens,
        reason = "test code: what the in-tests options of clippy.toml do not cover, in the \
                  programs outside the tests' functions and in the synthetic chip's \
                  rendering, which each test uses in part"
    )
)]

mod pac {
    include!(concat!(env!("OUT_DIR"), "/pending_bytes.rs"));
}
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/pending_bytes.rs"));

fn pend() {
    use oer_portable_machine_riscv::OnHart;
    use oer_portable_values_bounded::Index;
    let mut memory = [0_u32; 0x40];
    memory[0x70 / 4] = 0xffff_0000;
    {
        let pending = radio::Pending::<1, _>::host(&mut memory).unwrap();
        pending.pend(Index::constant::<1>(), &OnHart::<1>::host());
    }
    // The whole byte, and no other byte of its word.
    assert_eq!(memory[0x70 / 4], 0xffff_0100);
    {
        let (task, _irq) = radio::radio0_host(&mut memory).unwrap();
        assert_eq!(task.read_half(Index::constant::<1>()).v(), 1);
        assert_eq!(task.read_half(Index::constant::<0>()).v(), 0);
    }
    {
        let pending = radio::Pending::<1, _>::host(&mut memory).unwrap();
        pending.unpend(Index::constant::<1>(), &OnHart::<1>::host());
    }
    assert_eq!(memory[0x70 / 4], 0xffff_0000);
}

#[test]
fn a_shared_part_on_a_hart_local_instance_stores_its_images_with_its_hart_s_proof() {
    let rust = RENDERED;
    // One type a hart; its stores take that hart's proof, through `&self`.
    for item in [
        "pub struct Pending<const H: u8, P: oer_portable_machine_mmio::Placement",
        "pub fn pend(&self, index: oer_portable_values_bounded::Index<2>, _hart: &oer_portable_machine_riscv::OnHart<H>)",
        "pub fn unpend(&self, index: oer_portable_values_bounded::Index<2>, _hart: &oer_portable_machine_riscv::OnHart<H>)",
        "write_byte_shared_indexed::<0x70, 0x1, 2>(index, PEND_IMAGE)",
        "pub pending: (super::radio::Pending<0>, super::radio::Pending<1>,),",
        "type Sharing = oer_portable_machine_mmio::sharing::Shared;",
    ] {
        assert!(rust.contains(item), "{item}\n{rust}");
    }
    // The observer reads the bytes apart from its division, which claims
    // them not; the claims' check lists them once, by their shared block.
    assert!(rust.contains("const OBSERVED_SHARED_BYTES: &'static [usize] = &[0x70, 0x71];"));
    let pending = rust
        .split("pub struct Pending<")
        .nth(1)
        .and_then(|rest| rest.split("pub struct ").next())
        .expect("the pending part");
    assert!(!pending.contains("pub fn read_"), "no read: {pending}");
    assert!(
        !pending.contains("pub fn store_"),
        "no generic store: {pending}"
    );
    pend();
}
