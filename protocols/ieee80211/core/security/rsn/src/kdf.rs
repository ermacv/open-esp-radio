//! IEEE Std 802.11-2024 12.7.1.6.2 SHA-256 KDF.
use oer_portable_crypto_contracts_engine::hash::{HashEngine, Sha256};
use oer_portable_crypto_modes::{hash, hmac};
use zeroize::Zeroize;

/// The KDF of `key` over `label` and `context` into `output`, written in
/// order across its `M` blocks of `B` octets: the keys one derivation splits
/// into (a block each), or one block of a single output
/// (`core::array::from_mut`). A stop of `engine` leaves `output` erased.
pub(crate) fn kdf_sha256<H: HashEngine<Sha256>, const B: usize, const M: usize>(
    key: &[u8],
    label: &[u8],
    context: &[u8],
    output: &mut [[u8; B]; M],
    engine: &mut H,
) -> Result<(), H::Stop> {
    // The output's Length in bits, counted at build: eight a octet.
    let bits = const {
        let mut bits: u16 = 0;
        let mut octets = match B.checked_mul(M) {
            Some(octets) => octets,
            None => panic!("KDF output length must fit usize"),
        };
        while octets > 0 {
            bits = match bits.checked_add(8) {
                Some(bits) => bits,
                None => panic!("KDF output bit length must fit u16"),
            };
            octets = octets.saturating_sub(1);
        }
        bits
    };
    let mut code = [0; 8];
    let derived = engine
        .with_run(|run| {
            let mut keyed = hmac::Key::<Sha256>::default();
            keyed.set(run, key)?;
            let mut remaining = output.as_flattened_mut().iter_mut();
            for counter in 1_u16..=u16::MAX {
                if remaining.len() == 0 {
                    break;
                }
                keyed.tag(
                    run,
                    [
                        &KdfField::of(counter).to_bytes()[..],
                        label,
                        context,
                        &KdfField::of(bits).to_bytes(),
                    ],
                    &mut code,
                )?;
                hash::octets(&code, &mut remaining);
            }
            Ok(())
        })
        .flatten();
    code.zeroize();
    if derived.is_err() {
        output.zeroize();
    }
    derived
}

oer_portable_values_wire::bitfield! {
    /// The KDF's counter i and its Length: 16-bit little-endian integers.
    /// SOURCE: IEEE Std 802.11-2024, 12.7.1.6.2 (Key derivation function).
    struct KdfField[2] (little) {
        value, with_value: {u16} = 0..16;
    }
}

impl KdfField {
    const fn of(value: u16) -> Self {
        Self::from_bytes([0; 2]).with_value(value)
    }
}
