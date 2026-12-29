//! The crypto clocks' words over the journal: each operation's stores, in
//! their order, and the fields they leave.

use oer_soc_espressif_esp32s31_pac::instances;
use std::vec::Vec;

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{Direction, JournalLog};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use super::*;
use crate::{BootClocks, HpSysClkrstBootClock};
use crypto_ctrl0::RegCryptoClkSrcSel;

type Log = JournalLog<FromFacts>;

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
    Sha(ClockGate),
    ShaReset(Reset),
    GroupReleased,
    DsReleased,
    HmacReleased,
    EcdsaReleased,
}

/// Runs `body` over words filled with `fill`; the steps its stores make, each
/// store's in the order of the list above.
fn steps(
    fill: u32,
    body: impl for<'a> FnOnce(CryptoClocks<Hooked<'a, Log, instances::HpSysClkrst>>),
) -> Vec<Vec<Step>> {
    let log = JournalLog::new(FromFacts);
    log.fill(fill);
    let words = CryptoClockWords::new(
        CryptoClock::new(Block::hooked_at(&log, instances::HpSysClkrst)),
        Reference240::new(Reference240Word::new(Block::hooked_at(
            &log,
            instances::HpSysClkrst,
        ))),
    );
    let (_trunk, shares) = BootClocks::new(HpSysClkrstBootClock::new(Block::hooked_at(
        &log,
        instances::HpSysClkrst,
    )))
    .share_out();
    body(words.sharing(shares.crypto));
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
        let log = JournalLog::new(FromFacts);
        log.fill(value);
        let word =
            CryptoClock::new(Block::hooked_at(&log, instances::HpSysClkrst)).read_crypto_ctrl0();
        let reference = Reference240Word::new(Block::hooked_at(&log, instances::HpSysClkrst));
        let open = reference.read_ref_240m_ctrl0().reg_ref_240m_clk_en() == ClockGate::Enabled;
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
    step(
        was.reg_crypto_sha_clk_en() != is.reg_crypto_sha_clk_en(),
        Step::Sha(is.reg_crypto_sha_clk_en()),
    );
    step(
        was.reg_crypto_sha_rst_en() != is.reg_crypto_sha_rst_en(),
        Step::ShaReset(is.reg_crypto_sha_rst_en()),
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
            was.reg_crypto_hmac_rst_en(),
            is.reg_crypto_hmac_rst_en(),
            Step::HmacReleased,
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

/// What the guard's end leaves: the source before the gates.
fn off() -> [Vec<Step>; 3] {
    [
        std::vec![Step::Source(RegCryptoClkSrcSel::Xtal)],
        std::vec![Step::System(Disabled)],
        std::vec![Step::Bus(Disabled)],
    ]
}

/// The clocks go on from the reference, behind its gate, and off at the guard's end, the
/// source before the gates; the reference stays open. What is on behind that is as the first.
#[test]
fn a_guard_opens_the_reference_before_it_is_the_source_and_its_end_leaves_it_open() {
    let on = [
        std::vec![Step::System(Enabled)],
        std::vec![Step::Bus(Enabled)],
        std::vec![Step::Source(RegCryptoClkSrcSel::PllF240m)],
        // Of a word of zeros nothing stands in reset.
        std::vec![],
    ];
    let steps = steps(0, |mut clocks| {
        for _ in 0..2 {
            drop(clocks.on(CryptoSource::Reference240));
        }
    });
    let [first, second] = [0, 8].map(|from| &steps[from..from + 8]);
    assert_eq!(
        (steps.len(), &first[0]),
        (16, &std::vec![Step::ReferenceOpen])
    );
    for steps in [first, second] {
        assert_eq!((&steps[1..5], &steps[5..]), (&on[..], &off()[..]));
    }
}

#[test]
fn the_crystal_needs_no_reference_and_replaces_another_source() {
    assert_eq!(
        steps(u32::MAX, |mut clocks| drop(
            clocks.on(CryptoSource::Crystal)
        ))[..4],
        [
            std::vec![],
            std::vec![],
            std::vec![Step::Source(RegCryptoClkSrcSel::Xtal)],
            std::vec![
                Step::GroupReleased,
                Step::DsReleased,
                Step::HmacReleased,
                Step::EcdsaReleased
            ],
        ]
    );
}

/// The steps of `body` on the views of clocks that are on, over words filled
/// with `fill`.
fn lent(
    fill: u32,
    body: impl for<'a, 'b> FnOnce(CryptoViews<'b, Hooked<'a, Log, instances::HpSysClkrst>>),
) -> Vec<Vec<Step>> {
    let steps = steps(fill, |mut clocks| {
        body(clocks.on(CryptoSource::Crystal).lend());
    });
    // Between the four stores of the set-up and the three of the guard's end.
    steps[4..steps.len() - 3].to_vec()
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
fn sha_runs_from_its_reset_and_closes_its_gate_alone() {
    assert_eq!(
        lent(0, |views| {
            views.sha.run_from_reset();
            views.sha.reset();
            views.sha.close();
        }),
        [
            std::vec![Step::Sha(Enabled)],
            std::vec![Step::ShaReset(Asserted)],
            std::vec![Step::ShaReset(Released)],
            std::vec![Step::ShaReset(Asserted)],
            std::vec![Step::ShaReset(Released)],
            std::vec![Step::Sha(Disabled)],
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
