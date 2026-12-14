use super::{Chain, Next, Profile, Share, Step};
use crate::Resolutions;
use crate::tests::at;
use crate::tests::{
    LOAD_RA, RET, SAVE_RA, SP_DOWN_16, SP_DOWN_32, SP_UP_16, SP_UP_32, Symbol, TEXT, analyze, call,
    executable,
};
use oer_tools_analysis_riscv_decode::Offset;

const ROOT: u32 = TEXT;
const BIG: u32 = ROOT + 28;
const SMALL: u32 = BIG + 24;
const LEAF: u32 = SMALL + 24;

/// `root` (16) calls `big` (32) and `small` (16); each calls `leaf` (32).
/// The worst chain, root-big-leaf, reaches 80; root-small-leaf 64.
fn fixture() -> crate::Analysis {
    let calling = |name, at: u32, down, up, frame| Symbol {
        name,
        words: vec![down, SAVE_RA, call(at + 8, LEAF), LOAD_RA, up, RET],
        frame: Some(frame),
    };
    analyze(
        &executable(&[
            Symbol {
                name: "root",
                words: vec![
                    SP_DOWN_16,
                    SAVE_RA,
                    call(ROOT + 8, BIG),
                    call(ROOT + 12, SMALL),
                    LOAD_RA,
                    SP_UP_16,
                    RET,
                ],
                frame: Some(16),
            },
            calling("big", BIG, SP_DOWN_32, SP_UP_32, 32),
            calling("small", SMALL, SP_DOWN_16, SP_UP_16, 16),
            Symbol {
                name: "leaf",
                words: vec![SP_DOWN_32, SP_UP_32, RET],
                frame: Some(32),
            },
        ]),
        &[],
        &[],
    )
    .unwrap()
}

fn step(function: u32, frame: u64, entry: u64) -> Step {
    Step {
        function: at(function),
        frame,
        entry,
        recursion: false,
    }
}

#[test]
fn a_bound_s_profile_names_its_chain_costs_next_chains_and_shares() {
    let analysis = fixture();
    let resolutions = Resolutions::new();
    let bound = analysis.bound_with(at(ROOT), &resolutions).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(80)));
    let Profile::Read {
        bound,
        worst,
        installed,
        costs,
        next,
        shares,
    } = analysis.profile(&bound, &resolutions).unwrap()
    else {
        panic!("the profile finds the bound")
    };
    assert_eq!((bound, installed), (80, 0));
    assert_eq!(
        worst,
        Chain {
            steps: vec![step(ROOT, 16, 0), step(BIG, 32, 16), step(LEAF, 32, 48)],
            depth: 80,
        }
    );
    // Each frame zero in turn: the leaf's leaves 48 (big's chain without
    // it), big's and the root's leave the other chain's 64.
    assert_eq!(costs, [(at(LEAF), 32), (at(ROOT), 16), (at(BIG), 16)]);
    assert_eq!(
        next,
        [
            Next {
                avoided: at(BIG),
                unavoidable: vec![],
                chain: Some(Chain {
                    steps: vec![step(ROOT, 16, 0), step(SMALL, 16, 16), step(LEAF, 32, 32)],
                    depth: 64,
                }),
            },
            Next {
                avoided: at(LEAF),
                unavoidable: vec![],
                chain: Some(Chain {
                    steps: vec![step(ROOT, 16, 0), step(SMALL, 16, 16)],
                    depth: 32,
                }),
            },
        ]
    );
    let counted: Vec<(u64, u64)> = shares
        .iter()
        .map(|share| (share.percent, share.chains))
        .collect();
    assert_eq!(counted, [(50, 2), (75, 2), (90, 1), (100, 1)]);
    assert!(shares.iter().all(|share: &Share| !share.saturated));
}

#[test]
fn a_walk_that_does_not_find_the_bound_again_gives_nothing_more() {
    let analysis = fixture();
    let resolutions = Resolutions::new();
    let mut bound = analysis.bound_with(at(ROOT), &resolutions).unwrap();
    bound.partial = Offset::new(96);
    assert_eq!(
        analysis.profile(&bound, &resolutions).unwrap(),
        Profile::Differs {
            bound: 96,
            found: 80
        }
    );
}
