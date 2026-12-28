use std::vec::Vec;

use super::*;
use crate::test_hash::Counted;
use oer_portable_crypto_contracts_engine::{
    block::EngineStopped,
    hash::{Sha1, Sha256},
};
use sha2::Digest as _;

fn message(octets: usize) -> Vec<u8> {
    (0..octets).map(|octet| (octet * 7 + 1) as u8).collect()
}

/// Every place of the padding, against another implementation, in one piece and in many.
#[test]
fn every_length_agrees_with_another_implementation() {
    for octets_in in 0..=130 {
        let message = message(octets_in);
        for piece in [1, 5, 64, 200] {
            let mut engine = Counted::default();
            let mut state = [0; 5];
            digest::<Sha1, _>(&mut engine, message.chunks(piece), &mut state).unwrap();
            let mut found = [0; 20];
            octets(&state, &mut found);
            assert_eq!(found[..], sha1::Sha1::digest(&message)[..], "{octets_in}");
            // The length and its bit take nine octets more.
            assert_eq!(engine.compressions, (octets_in + 9).div_ceil(64));

            let mut state = [0; 8];
            digest::<Sha256, _>(&mut engine, message.chunks(piece), &mut state).unwrap();
            let mut found = [0; 32];
            octets(&state, &mut found);
            assert_eq!(found[..], sha2::Sha256::digest(&message)[..], "{octets_in}");
        }
    }
}

#[test]
fn a_stop_at_any_block_is_answered_and_leaves_no_state() {
    let message = message(130);
    for stops_at in 0..3 {
        let mut engine = Counted {
            stops_at: Some(stops_at),
            ..Counted::default()
        };
        let mut state = [!0; 8];
        assert_eq!(
            digest::<Sha256, _>(&mut engine, [message.as_slice()], &mut state),
            Err(EngineStopped)
        );
        assert_eq!(state, [0; 8]);
        assert_eq!(engine.compressions, stops_at + 1, "nothing behind the stop");
    }
}

#[test]
fn a_digest_s_first_octets_are_given_alone() {
    let mut four = [0; 4];
    octets(&[0x0403_0201_u32, 5], &mut four);
    assert_eq!(four, [1, 2, 3, 4]);
    let mut longer = [9; 6];
    octets(&[0x0403_0201_u32], &mut longer);
    assert_eq!(longer, [1, 2, 3, 4, 9, 9]);
}

#[test]
fn the_software_engine_passes_the_conformance_cases() {
    crate::conformance::hashes(&mut oer_portable_crypto_software_hash::SoftwareHash);
}
