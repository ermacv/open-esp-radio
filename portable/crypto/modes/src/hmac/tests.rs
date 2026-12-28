use std::vec::Vec;

use super::*;
use crate::test_hash::Counted;
use hmac::Mac as _;
use oer_portable_crypto_contracts_engine::{
    block::EngineStopped,
    hash::{Sha1, Sha256},
};

fn message(octets: usize) -> Vec<u8> {
    (0..octets).map(|octet| (octet * 5 + 3) as u8).collect()
}

fn octets_of(state: &impl AsRef<[u32]>) -> Vec<u8> {
    state
        .as_ref()
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect()
}

/// Keys around a word's and a block's length, and messages around a block's end, against another
/// implementation.
#[test]
fn every_length_of_a_key_and_a_message_agrees_with_another_implementation() {
    for key in [0, 1, 3, 4, 16, 32, 63, 64, 65, 128, 200] {
        let key = message(key);
        for octets in [0, 1, 55, 56, 63, 64, 65, 121] {
            let message = message(octets);
            let mut engine = Counted::default();
            let mut code = [0; 5];
            tag::<Sha1, _>(&mut engine, &key, message.chunks(50), &mut code).unwrap();
            let mut expected = hmac::Hmac::<sha1::Sha1>::new_from_slice(&key).unwrap();
            expected.update(&message);
            assert_eq!(octets_of(&code)[..], expected.finalize().into_bytes()[..]);

            let mut code = [0; 8];
            tag::<Sha256, _>(&mut engine, &key, message.chunks(50), &mut code).unwrap();
            let mut expected = hmac::Hmac::<sha2::Sha256>::new_from_slice(&key).unwrap();
            expected.update(&message);
            assert_eq!(octets_of(&code)[..], expected.finalize().into_bytes()[..]);
        }
    }
}

#[test]
fn a_key_s_pads_are_hashed_once_for_all_its_codes() {
    let mut engine = Counted::default();
    HashEngine::<Sha256>::with_run(&mut engine, |run| {
        let mut key = Key::<Sha256>::default();
        key.set(run, b"key").unwrap();
        let mut codes = [[0; 8]; 2];
        for code in &mut codes {
            key.tag(run, [&b"one block"[..]], code).unwrap();
        }
        assert_eq!(codes[0], codes[1]);
    })
    .unwrap();
    assert_eq!((engine.runs, engine.compressions), (1, 2 + 2 * 2));
}

#[test]
fn a_code_verifies_by_its_first_octets_and_no_other_does() {
    let mut code = [0; 5];
    let mut engine = Counted::default();
    tag::<Sha1, _>(&mut engine, b"key", [&b"message"[..]], &mut code).unwrap();
    let mut first = [0; 16];
    crate::hash::octets(&code, &mut first);
    let mut verified = |expected: &[u8; 16]| {
        verify::<Sha1, _, 16>(&mut engine, b"key", [&b"message"[..]], expected)
    };
    assert_eq!(verified(&first), Ok(()));
    for octet in [0, 15] {
        let mut other = first;
        other[octet] ^= 1;
        assert_eq!(verified(&other), Err(HmacVerifyError::InvalidCode));
    }
}

#[test]
fn a_stop_at_any_block_is_answered_and_leaves_no_code_and_no_key() {
    let long = [7; 65];
    // The key's digest is two blocks, its pads two, the message and the outer hash one each.
    for stops_at in 0..6 {
        let stopping = || Counted {
            stops_at: Some(stops_at),
            ..Counted::default()
        };
        let mut code = [!0; 8];
        assert_eq!(
            tag::<Sha256, _>(&mut stopping(), &long, [&b"message"[..]], &mut code),
            Err(EngineStopped)
        );
        assert_eq!(code, [0; 8]);
        assert_eq!(
            verify::<Sha256, _, 32>(&mut stopping(), &long, [&b"message"[..]], &[0; 32]),
            Err(HmacVerifyError::Engine(EngineStopped))
        );
        let mut key = Key::<Sha256>::default();
        let set =
            HashEngine::<Sha256>::with_run(&mut stopping(), |run| key.set(run, &long)).unwrap();
        assert_eq!(set.is_err(), stops_at < 4);
        assert_eq!((key.inner, key.outer) == ([0; 8], [0; 8]), stops_at < 4);
    }
}

#[test]
fn a_key_is_erased_on_drop() {
    fn erased<T: ZeroizeOnDrop>() {}
    erased::<Key<Sha1>>();
    erased::<Padded>();
}
