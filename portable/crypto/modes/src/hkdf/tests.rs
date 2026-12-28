use super::*;
use crate::test_hash::Counted;
use oer_portable_crypto_contracts_engine::{
    block::EngineStopped,
    hash::{HashEngine, Sha256},
};

/// RFC 5869, A.1 and A.3: with a salt and an info, and with neither.
#[test]
fn the_standard_s_vectors_with_a_salt_and_without() {
    let salted: [u8; 13] = core::array::from_fn(|octet| octet as u8);
    let info: [u8; 10] = core::array::from_fn(|octet| 0xf0 + octet as u8);
    for (salt, info, expected) in [
        (
            &salted[..],
            &info[..],
            [
                0x3c, 0xb2, 0x5f, 0x25, 0xfa, 0xac, 0xd5, 0x7a, 0x90, 0x43, 0x4f, 0x64, 0xd0, 0x36,
                0x2f, 0x2a, 0x2d, 0x2d, 0x0a, 0x90, 0xcf, 0x1a, 0x5a, 0x4c, 0x5d, 0xb0, 0x2d, 0x56,
                0xec, 0xc4, 0xc5, 0xbf, 0x34, 0x00, 0x72, 0x08, 0xd5, 0xb8, 0x87, 0x18, 0x58, 0x65,
            ],
        ),
        (
            &[],
            &[],
            [
                0x8d, 0xa4, 0xe7, 0x75, 0xa5, 0x63, 0xc1, 0x8f, 0x71, 0x5f, 0x80, 0x2a, 0x06, 0x3c,
                0x5a, 0x31, 0xb8, 0xa1, 0x1f, 0x5c, 0x5e, 0xe1, 0x87, 0x9e, 0xc3, 0x45, 0x4e, 0x5f,
                0x3c, 0x73, 0x8d, 0x2d, 0x9d, 0x20, 0x13, 0x95, 0xfa, 0xa4, 0xb6, 0x1a, 0x96, 0xc8,
            ],
        ),
    ] {
        let mut output = [0; 42];
        HashEngine::<Sha256>::with_run(&mut Counted::default(), |run| {
            let mut key = Key::<Sha256>::default();
            extract(run, salt, [&[0x0b; 22][..]], &mut key).unwrap();
            expand(run, &key, info, &mut output).unwrap();
        })
        .unwrap();
        assert_eq!(output, expected);
    }
}

#[test]
fn a_stop_leaves_no_key_and_no_output() {
    // Six blocks extract and set the key; each digest of the output takes two.
    for stops_at in 0..10 {
        let mut engine = Counted {
            stops_at: Some(stops_at),
            ..Counted::default()
        };
        let mut output = [!0; 42];
        let mut key = Key::<Sha256>::default();
        let stopped = HashEngine::<Sha256>::with_run(&mut engine, |run| {
            extract(run, b"salt", [&b"input"[..]], &mut key)?;
            expand(run, &key, b"info", &mut output)
        })
        .unwrap();
        assert_eq!(stopped, Err(EngineStopped));
        if stops_at < 6 {
            assert_eq!((key.inner, key.outer), ([0; 8], [0; 8]));
        } else {
            assert_eq!(output, [0; 42]);
        }
    }
}
