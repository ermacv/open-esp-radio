//! `RADIO1` and the ETM hart-local on 2 harts.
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
    include!(concat!(env!("OUT_DIR"), "/hart_local_2.rs"));
}
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/hart_local_2.rs"));

fn partition() {
    assert_eq!(HARTS, 2);
    let _: fn(ownership::Claims) -> ownership::Partitions = ownership::partition;
    let _ =
        |p: ownership::Partitions| -> ([radio::Second; HARTS], [etm::EtmHigh; HARTS], radio::Task) {
            (p.second.second, p.etm.etm_high, p.radio.task)
        };
}

#[test]
fn a_hart_local_instance_is_claimed_once_per_hart() {
    let harts = 2_u32;
    let rust = RENDERED;
    // Standalone parts and the division of a hart-local instance are
    // arrays of HARTS owners; every other part keeps its one owner.
    for member in [
        "pub second: [super::radio::Second; super::HARTS],",
        "pub second_events: [super::radio::SecondEvents; super::HARTS],",
        "pub etm_low: [super::etm::EtmLow; super::HARTS],",
        "pub etm_high: [super::etm::EtmHigh; super::HARTS],",
        "pub task: super::radio::Task,",
        "pub counter: super::counter::Counter,",
    ] {
        assert!(rust.contains(member), "{member}\n{rust}");
    }
    let claims = rust
        .lines()
        .find(|line| line.starts_with("pub type Claims"))
        .expect("the claims are listed");
    for (claim, count) in [
        ("super::radio::SecondClaim", harts),
        ("super::radio::SecondEventsClaim", harts),
        ("super::etm::EtmDivisionClaim", harts),
        ("super::radio::Radio0DivisionClaim", 1),
        ("super::counter::CounterClaim", 1),
    ] {
        assert_eq!(
            claims.matches(&format!("{claim},")).count()
                + claims.matches(&format!("{claim})")).count(),
            count as usize,
            "{claim} in {claims}"
        );
    }
    // One disjointness check per hart context, each over every block.
    let checks = rust
        .split("const _: () = if !oer_portable_machine_mmio::check::disjoint_blocks(")
        .skip(1)
        .collect::<Vec<_>>();
    assert_eq!(checks.len(), harts as usize, "{rust}");
    for check in &checks {
        for block in [
            "<super::radio::SecondWords as",
            "<super::etm::EtmDivision as",
            "<super::radio::Radio0Division as",
            "<super::counter::CounterWords as",
        ] {
            // Each block once, with its words and its bytes.
            for list in ["WORDS", "BYTES"] {
                let listed = format!("{block} oer_portable_machine_mmio::Registers>::{list}");
                assert_eq!(check.matches(&listed).count(), 1, "{listed} in {check}");
            }
        }
    }
    // The program builds, so every per-hart check holds and the
    // partition fills each array with the hart count's owners.
    partition();
}
