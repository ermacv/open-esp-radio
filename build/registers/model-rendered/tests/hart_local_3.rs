//! `RADIO1` and the ETM hart-local on 3 harts.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/hart_local_3.rs"));
}
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/hart_local_3.rs"));

fn partition() {
    assert_eq!(HARTS, 3);
    let _: fn(ownership::Claims) -> ownership::Partitions = ownership::partition;
    let _ = |p: ownership::Partitions| -> (
        (radio::Second<0>, radio::Second<1>, radio::Second<2>),
        (etm::EtmHigh<0>, etm::EtmHigh<1>, etm::EtmHigh<2>),
        radio::Task,
    ) { (p.second.second, p.etm.etm_high, p.radio.task) };
}

#[test]
fn a_hart_local_instance_is_claimed_once_per_hart() {
    let harts = 3_u32;
    let rust = RENDERED;
    // Standalone parts and the division of a hart-local instance are
    // an owner a hart, each of its own type; every other part keeps its one owner.
    for member in [
        "pub second: (super::radio::Second<0>, super::radio::Second<1>, super::radio::Second<2>,),",
        "pub second_events: (super::radio::SecondEvents<0>, super::radio::SecondEvents<1>, super::radio::SecondEvents<2>,),",
        "pub etm_low: (super::etm::EtmLow<0>, super::etm::EtmLow<1>, super::etm::EtmLow<2>,),",
        "pub etm_high: (super::etm::EtmHigh<0>, super::etm::EtmHigh<1>, super::etm::EtmHigh<2>,),",
        "pub task: super::radio::Task<P::At<super::instances::Radio0>>,",
        "pub counter: super::counter::Counter<P::At<super::instances::Counter>>,",
        // A partition with a part of the hart that runs is the chip's alone.
        "pub struct SecondPeripherals {",
        "pub struct EtmPeripherals {",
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
    // partition fills each tuple with the hart count's owners.
    partition();
}
