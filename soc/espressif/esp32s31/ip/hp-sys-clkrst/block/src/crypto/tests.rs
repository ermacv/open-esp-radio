//! The crypto clocks' words over the journal: each operation's stores, in
//! their order, and the fields they leave.

use std::vec::Vec;

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{AsWritten, Direction, JournalLog};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::*;
use crypto_ctrl0::RegCryptoClkSrcSel;

type Log = JournalLog<AsWritten>;

/// The word a store left, by the fields these tests ask for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    ReferenceOpen,
    System(ClockGate),
    Bus(ClockGate),
    Source(RegCryptoClkSrcSel),
    Aes(ClockGate),
    AesReset(Reset),
    Ecc(ClockGate),
    EccReset(Reset),
    GroupReleased,
    DsReleased,
    EcdsaReleased,
}

/// Runs `body` over words filled with `fill`; the steps its stores make, each
/// store's in the order of the list above.
fn steps(
    fill: u32,
    body: impl for<'a> FnOnce(CryptoClocks<Hooked<'a, Log>>, Reference240<Hooked<'a, Log>>),
) -> Vec<Vec<Step>> {
    let mut log = JournalLog::new(AsWritten);
    let memory = log.block(regions::hp_sys_clkrst::REGION, fill);
    body(
        CryptoClocks::new(CryptoClock::new(
            Block::hooked(&log, memory).expect("the word"),
        )),
        Reference240::new(Reference240Word::new(
            Block::hooked(&log, memory).expect("the reference's word"),
        )),
    );
    // Each store read back through the parts' own getters, on fresh words.
    let mut before = std::collections::BTreeMap::new();
    let mut found = Vec::new();
    for access in log.accesses() {
        if access.direction != Direction::Write {
            continue;
        }
        let was = *before.get(&access.offset).unwrap_or(&fill);
        found.push(changes(access.offset, was, access.value));
        before.insert(access.offset, access.value);
    }
    found
}

/// What changed between two values of the word at `offset`.
fn changes(offset: Offset, was: u32, is: u32) -> Vec<Step> {
    let read = |value| {
        let mut log = JournalLog::new(AsWritten);
        let memory = log.block(regions::hp_sys_clkrst::REGION, value);
        let word =
            CryptoClock::new(Block::hooked(&log, memory).expect("the word")).read_crypto_ctrl0();
        let reference = Reference240Word::new(Block::hooked(&log, memory).expect("its word"));
        let open = reference.read_ref_240m_ctrl0().reg_ref_240m_clk_en();
        let reference_at = log.accesses().last().expect("the read").offset;
        (word, open, reference_at)
    };
    let ((was, _, reference_at), (is, open, _)) = (read(was), read(is));
    if offset == reference_at {
        assert!(open, "the reference is only opened");
        return std::vec![Step::ReferenceOpen];
    }
    let gate = |open: bool| {
        if open {
            ClockGate::Enabled
        } else {
            ClockGate::Disabled
        }
    };
    let mut steps = Vec::new();
    let mut step = |changed: bool, step: Step| {
        if changed {
            steps.push(step);
        }
    };
    step(
        was.reg_crypto_sys_clk_en() != is.reg_crypto_sys_clk_en(),
        Step::System(gate(is.reg_crypto_sys_clk_en())),
    );
    step(
        was.reg_crypto_sec_clk_en() != is.reg_crypto_sec_clk_en(),
        Step::Bus(gate(is.reg_crypto_sec_clk_en())),
    );
    step(
        was.reg_crypto_clk_src_sel() != is.reg_crypto_clk_src_sel(),
        Step::Source(is.reg_crypto_clk_src_sel()),
    );
    step(
        was.reg_crypto_aes_clk_en() != is.reg_crypto_aes_clk_en(),
        Step::Aes(is.reg_crypto_aes_clk_en()),
    );
    step(
        was.reg_crypto_aes_rst_en() != is.reg_crypto_aes_rst_en(),
        Step::AesReset(is.reg_crypto_aes_rst_en()),
    );
    step(
        was.reg_crypto_ecc_clk_en() != is.reg_crypto_ecc_clk_en(),
        Step::Ecc(is.reg_crypto_ecc_clk_en()),
    );
    step(
        was.reg_crypto_ecc_rst_en() != is.reg_crypto_ecc_rst_en(),
        Step::EccReset(is.reg_crypto_ecc_rst_en()),
    );
    for (was, is, released) in [
        (
            was.reg_crypto_rst_en(),
            is.reg_crypto_rst_en(),
            Step::GroupReleased,
        ),
        (
            was.reg_crypto_ds_rst_en(),
            is.reg_crypto_ds_rst_en(),
            Step::DsReleased,
        ),
        (
            was.reg_crypto_ecdsa_rst_en(),
            is.reg_crypto_ecdsa_rst_en(),
            Step::EcdsaReleased,
        ),
    ] {
        assert!(!is || was, "no other block's reset is asserted");
        step(was != is, released);
    }
    steps
}

use ClockGate::{Disabled, Enabled};
use Reset::{Asserted, Released};

#[test]
fn a_set_up_opens_the_reference_before_it_is_the_source() {
    assert_eq!(
        steps(0, |clocks, reference| {
            let _on = clocks.set_up(CryptoSource::Reference240(reference));
        }),
        [
            std::vec![Step::ReferenceOpen],
            std::vec![Step::System(Enabled)],
            std::vec![Step::Bus(Enabled)],
            std::vec![Step::Source(RegCryptoClkSrcSel::PllF240m)],
            // Of a word of zeros nothing stands in reset.
            std::vec![],
        ]
    );
}

#[test]
fn the_crystal_needs_no_reference_and_replaces_another_source() {
    assert_eq!(
        steps(u32::MAX, |clocks, _| {
            let _on = clocks.set_up(CryptoSource::Crystal);
        }),
        [
            std::vec![],
            std::vec![],
            std::vec![Step::Source(RegCryptoClkSrcSel::Xtal)],
            std::vec![Step::GroupReleased, Step::DsReleased, Step::EcdsaReleased],
        ]
    );
}

#[test]
fn a_take_down_leaves_the_source_before_the_gates_and_gives_the_reference_back() {
    let steps = steps(0, |clocks, reference| {
        let (clocks, source) = clocks
            .set_up(CryptoSource::Reference240(reference))
            .take_down();
        // What came back sets up again, as the first time.
        assert!(matches!(source, CryptoSource::Reference240(_)));
        let _on = clocks.set_up(source);
    });
    let (first, rest) = steps.split_at(5);
    let (down, second) = rest.split_at(3);
    assert_eq!(
        down,
        [
            std::vec![Step::Source(RegCryptoClkSrcSel::Xtal)],
            std::vec![Step::System(Disabled)],
            std::vec![Step::Bus(Disabled)],
        ]
    );
    assert_eq!(second[1..], first[1..]);
}

/// The steps of `body` on the views of clocks that are on, over words filled
/// with `fill`.
fn lent(
    fill: u32,
    body: impl for<'a, 'b> FnOnce(CryptoViews<'b, Hooked<'a, Log>>),
) -> Vec<Vec<Step>> {
    let steps = steps(fill, |clocks, _| {
        let mut clocks = clocks.set_up(CryptoSource::Crystal);
        body(clocks.lend());
    });
    steps[4..].to_vec()
}

#[test]
fn aes_runs_from_its_reset_and_closes_its_gate_alone() {
    assert_eq!(
        lent(0, |views| {
            views.aes.run_from_reset();
            views.aes.reset();
            views.aes.close();
        }),
        [
            std::vec![Step::Aes(Enabled)],
            std::vec![Step::AesReset(Asserted)],
            std::vec![Step::AesReset(Released)],
            std::vec![Step::AesReset(Asserted)],
            std::vec![Step::AesReset(Released)],
            std::vec![Step::Aes(Disabled)],
        ]
    );
}

#[test]
fn ecc_runs_from_its_reset_and_closes_its_gate_alone() {
    assert_eq!(
        lent(0, |views| {
            views.ecc.run_from_reset();
            views.ecc.reset();
            views.ecc.close();
        }),
        [
            std::vec![Step::Ecc(Enabled)],
            std::vec![Step::EccReset(Asserted)],
            std::vec![Step::EccReset(Released)],
            std::vec![Step::EccReset(Asserted)],
            std::vec![Step::EccReset(Released)],
            std::vec![Step::Ecc(Disabled)],
        ]
    );
}

#[test]
fn a_view_keeps_what_the_other_wrote() {
    // One after the other on the one word: each write reads the word anew.
    assert_eq!(
        lent(0, |views| {
            views.aes.run_from_reset();
            views.ecc.run_from_reset();
            views.aes.close();
            views.ecc.reset();
        }),
        [
            std::vec![Step::Aes(Enabled)],
            std::vec![Step::AesReset(Asserted)],
            std::vec![Step::AesReset(Released)],
            std::vec![Step::Ecc(Enabled)],
            std::vec![Step::EccReset(Asserted)],
            std::vec![Step::EccReset(Released)],
            std::vec![Step::Aes(Disabled)],
            std::vec![Step::EccReset(Asserted)],
            std::vec![Step::EccReset(Released)],
        ]
    );
}
