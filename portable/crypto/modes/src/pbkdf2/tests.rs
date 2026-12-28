use std::vec::Vec;

use super::*;
use crate::test_hash::Counted;
use oer_portable_crypto_contracts_engine::{
    block::EngineStopped,
    hash::{HashEngine, Sha1, Sha256},
};

/// The key of `blocks` blocks after `rounds` rounds, turned `turn` at a time.
fn derived<H: Hash<State = [u32; W]>, const W: usize>(
    engine: &mut Counted,
    (blocks, rounds, turn): (u32, u32, u32),
) -> Vec<u8>
where
    Counted: HashEngine<H, Stop = EngineStopped>,
{
    let mut key = Key::<H>::default();
    engine
        .with_run(|run| key.set(run, b"password"))
        .flatten()
        .unwrap();
    let mut octets = Vec::new();
    for number in 1..=blocks {
        let mut block = Block::<H>::default();
        engine
            .with_run(|run| block.begin(run, &key, b"salt", number))
            .flatten()
            .unwrap();
        let mut left = rounds - 1;
        while left > 0 {
            let now = left.min(turn);
            engine
                .with_run(|run| block.go_on(run, &key, now))
                .flatten()
                .unwrap();
            left -= now;
        }
        octets.extend(block.sum().iter().flat_map(|word| word.to_le_bytes()));
    }
    octets
}

/// RFC 6070, 2, with 4096 rounds, and the crate's answer for more blocks and by SHA-256.
#[test]
fn a_key_is_the_standard_s_whatever_its_turns() {
    let mut expected = [0; 40];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(b"password", b"salt", 4096, &mut expected);
    assert_eq!(expected[..4], [0x4b, 0x00, 0x79, 0x01]);
    for turn in [16, 5000] {
        assert_eq!(
            derived::<Sha1, 5>(&mut Counted::default(), (2, 4096, turn)),
            expected
        );
    }
    let mut expected = [0; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(b"password", b"salt", 50, &mut expected);
    assert_eq!(
        derived::<Sha256, 8>(&mut Counted::default(), (1, 50, 7)),
        expected
    );
}

#[test]
fn a_round_is_two_compressions_and_writes_its_digests_alone() {
    let mut engine = Counted::default();
    derived::<Sha1, 5>(&mut engine, (1, 11, 10));
    // The key's pads, the first round, and ten more.
    assert_eq!(engine.compressions, 2 + 2 + 2 * 10);
    assert_eq!(engine.writes[..5], [16, 16, 16, 16, 16]);
    assert_eq!(engine.writes[5..], [5; 20]);
}

#[test]
fn a_stop_leaves_nothing_of_the_block() {
    let mut key = Key::<Sha1>::default();
    HashEngine::<Sha1>::with_run(&mut Counted::default(), |run| key.set(run, b"password"))
        .unwrap()
        .unwrap();
    for stops_at in 0..6 {
        let mut engine = Counted {
            stops_at: Some(stops_at),
            ..Counted::default()
        };
        let mut block = Block::<Sha1>::default();
        let stopped = HashEngine::<Sha1>::with_run(&mut engine, |run| {
            block.begin(run, &key, b"salt", 1)?;
            block.go_on(run, &key, 9)
        })
        .unwrap();
        assert_eq!(stopped, Err(EngineStopped));
        assert_eq!((block.last, block.sum), ([0; 5], [0; 5]), "{stops_at}");
    }
}
