#![expect(
    clippy::disallowed_macros,
    clippy::expect_used,
    reason = "test support that asserts: an engine that breaks a case panics with what it observed, so its test fails"
)]
//! The shared conformance cases of every engine: of an AES-128 engine its RFC 3394 unwrap
//! ([`crate::rfc3394::unwrap`]), [`key_unwrap_rfc3394`]; of a hash engine the standards' vectors
//! of a digest, HMAC and PBKDF2, [`hashes`]. An engine's tests
//! call it with the engine; an engine that breaks a case panics with what it
//! observed, so the test fails.

use crate::rfc3394::{KeyUnwrapError, unwrap};
use oer_portable_crypto_contracts_engine::{
    Aes128Key,
    block::Aes128Engine,
    hash::{HashEngine, Sha1, Sha256},
};

/// The key-encryption key of RFC 3394 §4.1.
pub const RFC3394_4_1_KEK: [u8; 16] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
];
/// The key data of RFC 3394 §4.1.
pub const RFC3394_4_1_KEY_DATA: [u8; 16] = [
    0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
];
/// The ciphertext of RFC 3394 §4.1.
pub const RFC3394_4_1_CIPHERTEXT: [u8; 24] = [
    0x1f, 0xa6, 0x8b, 0x0a, 0x81, 0x12, 0xb4, 0x47, 0xae, 0xf3, 0x4b, 0xd8, 0xfb, 0x5a, 0x7b, 0x82,
    0x9d, 0x3e, 0x86, 0x23, 0x71, 0xd2, 0xcf, 0xe5,
];

/// An AES-128 RFC 3394 unwrap engine:
/// - unwraps the §4.1 vector to its key data, in place;
/// - refuses a changed ciphertext as `IntegrityCheckFailed` and clears the
///   buffer;
/// - refuses data of fewer than three semiblocks, or not semiblocks, as
///   `InvalidLength`;
/// - takes the next unwrap after a refusal.
///
/// # Panics
///
/// The engine breaks a case.
pub fn key_unwrap_rfc3394<E: Aes128Engine>(engine: &mut E)
where
    E::Stop: core::fmt::Debug + PartialEq,
{
    let kek = Aes128Key::copy_from(&RFC3394_4_1_KEK);
    let mut buffer = RFC3394_4_1_CIPHERTEXT;
    let plaintext = unwrap(engine, &kek, &mut buffer).expect("RFC 3394 §4.1 unwraps");
    assert_eq!(
        plaintext, &RFC3394_4_1_KEY_DATA,
        "RFC 3394 §4.1 unwraps to its key data"
    );
    assert_eq!(
        buffer[..8],
        [0xa6; 8],
        "the first semiblock holds the verified initial value"
    );

    let mut changed = RFC3394_4_1_CIPHERTEXT;
    // The last byte (0xe5) masked with itself: zero. A mask that is the
    // byte also tells `^=` from `&=` and `|=`, which would leave it.
    changed[23] ^= RFC3394_4_1_CIPHERTEXT[23];
    assert_eq!(
        unwrap(engine, &kek, &mut changed).err(),
        Some(KeyUnwrapError::IntegrityCheckFailed),
        "a changed ciphertext fails the integrity check"
    );
    assert_eq!(changed, [0; 24], "an integrity failure clears the buffer");

    let mut short = [0; 16];
    for (to, from) in short.iter_mut().zip(RFC3394_4_1_CIPHERTEXT) {
        *to = from;
    }
    assert_eq!(
        unwrap(engine, &kek, &mut short).err(),
        Some(KeyUnwrapError::InvalidLength),
        "one semiblock of key data is outside RFC 3394"
    );

    let mut odd = [0; 25];
    for (to, from) in odd.iter_mut().zip(RFC3394_4_1_CIPHERTEXT) {
        *to = from;
    }
    assert_eq!(
        unwrap(engine, &kek, &mut odd).err(),
        Some(KeyUnwrapError::InvalidLength),
        "data that is not semiblocks is refused"
    );

    let mut again = RFC3394_4_1_CIPHERTEXT;
    assert_eq!(
        unwrap(engine, &kek, &mut again).map(|plaintext| &*plaintext),
        Ok(&RFC3394_4_1_KEY_DATA[..]),
        "the engine serves its next unwrap after a refusal"
    );
}

/// The octets of `words`, each written as the standards write them.
fn written<const W: usize>(words: [u32; W]) -> [u32; W] {
    words.map(u32::swap_bytes)
}

/// An engine of both hashes:
/// - gives the digests of FIPS 180-4's examples of one block and of two;
/// - gives the codes of RFC 2202 (3, case 2) and of RFC 4231 (4.3);
/// - gives the key of RFC 6070 (2) after two rounds;
/// - takes a run by either hash behind one by the other.
///
/// # Panics
///
/// The engine breaks a case.
pub fn hashes<E: HashEngine<Sha1> + HashEngine<Sha256>>(engine: &mut E)
where
    <E as HashEngine<Sha1>>::Stop: core::fmt::Debug,
    <E as HashEngine<Sha256>>::Stop: core::fmt::Debug,
{
    const TWO_BLOCKS: &[u8] = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
    for (message, sha1, sha256) in [
        (
            &b"abc"[..],
            [
                0xa999_3e36,
                0x4706_816a,
                0xba3e_2571,
                0x7850_c26c,
                0x9cd0_d89d,
            ],
            [
                0xba78_16bf,
                0x8f01_cfea,
                0x4141_40de,
                0x5dae_2223,
                0xb003_61a3,
                0x9617_7a9c,
                0xb410_ff61,
                0xf200_15ad,
            ],
        ),
        (
            TWO_BLOCKS,
            [
                0x8498_3e44,
                0x1c3b_d26e,
                0xbaae_4aa1,
                0xf951_29e5,
                0xe546_70f1,
            ],
            [
                0x248d_6a61,
                0xd206_38b8,
                0xe5c0_2693,
                0x0c3e_6039,
                0xa33c_e459,
                0x64ff_2167,
                0xf6ec_edd4,
                0x19db_06c1,
            ],
        ),
    ] {
        let mut state = [0; 5];
        crate::hash::digest::<Sha1, _>(engine, [message], &mut state).expect("a digest");
        assert_eq!(state, written(sha1), "FIPS 180-4, SHA-1");
        let mut state = [0; 8];
        crate::hash::digest::<Sha256, _>(engine, [message], &mut state).expect("a digest");
        assert_eq!(state, written(sha256), "FIPS 180-4, SHA-256");
    }
    const MESSAGE: &[u8] = b"what do ya want for nothing?";
    let mut code = [0; 5];
    crate::hmac::tag::<Sha1, _>(engine, b"Jefe", [MESSAGE], &mut code).expect("a code");
    assert_eq!(
        code,
        written([
            0xeffc_df6a,
            0xe5eb_2fa2,
            0xd274_16d5,
            0xf184_df9c,
            0x259a_7c79
        ]),
        "RFC 2202, 3, case 2"
    );
    let mut code = [0; 8];
    crate::hmac::tag::<Sha256, _>(engine, b"Jefe", [MESSAGE], &mut code).expect("a code");
    assert_eq!(
        code,
        written([
            0x5bdc_c146,
            0xbf60_754e,
            0x6a04_2426,
            0x0895_75c7,
            0x5a00_3f08,
            0x9d27_3983,
            0x9dec_58b9,
            0x64ec_3843,
        ]),
        "RFC 4231, 4.3"
    );
    let mut block = crate::pbkdf2::Block::<Sha1>::default();
    HashEngine::<Sha1>::with_run(engine, |run| {
        let mut key = crate::hmac::Key::default();
        key.set(run, b"password")?;
        block.begin(run, &key, b"salt", 1)?;
        block.go_on(run, &key, 1)
    })
    .flatten()
    .expect("a key");
    assert_eq!(
        *block.sum(),
        written([
            0xea6c_014d,
            0xc72d_6f8c,
            0xcd1e_d92a,
            0xce1d_41f0,
            0xd8de_8957
        ]),
        "RFC 6070, 2, two rounds"
    );
}
