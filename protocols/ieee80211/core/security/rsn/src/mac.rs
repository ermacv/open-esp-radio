//! The codes of this core over a lent hash engine: HMAC's algorithm is
//! `oer-portable-crypto-modes`'.
use oer_portable_crypto_contracts_engine::hash::{HashEngine, Sha1, Sha256};
use oer_portable_crypto_modes::{
    hash,
    hmac::{self, HmacVerifyError},
};
use zeroize::Zeroize;

/// The first `N` octets of HMAC-SHA-1 of the message whose pieces `message` gives.
pub(crate) fn sha1<'m, H: HashEngine<Sha1>, const N: usize>(
    key: &[u8],
    message: impl IntoIterator<Item = &'m [u8]>,
    first: &mut [u8; N],
    engine: &mut H,
) -> Result<(), H::Stop> {
    let mut code = [0; 5];
    hmac::tag::<Sha1, _>(engine, key, message, &mut code)?;
    hash::octets(&code, first);
    code.zeroize();
    Ok(())
}

/// Whether `first` is the first octets of HMAC-SHA-1 of the message, compared in constant
/// time: it is, or why it is not known to be.
pub(crate) fn sha1_is<'m, H: HashEngine<Sha1>, const N: usize>(
    key: &[u8],
    message: impl IntoIterator<Item = &'m [u8]>,
    first: &[u8; N],
    engine: &mut H,
) -> Result<(), HmacVerifyError<H::Stop>> {
    hmac::verify::<Sha1, _, N>(engine, key, message, first)
}

/// `key` as the block HMAC-SHA-256 takes it: with zeros after it, or its
/// digest when it is longer than a block (RFC 2104, 2). HMAC under the block
/// is HMAC under the key.
pub(crate) fn sha256_key<H: HashEngine<Sha256>>(
    key: &[u8],
    engine: &mut H,
) -> Result<[u8; 64], H::Stop> {
    let mut block = [0; 64];
    if key.len() > block.len() {
        let mut digest = [0; 8];
        hash::digest::<Sha256, _>(engine, [key], &mut digest)?;
        hash::octets(&digest, &mut block);
        digest.zeroize();
    } else {
        for (target, source) in block.iter_mut().zip(key) {
            *target = *source;
        }
    }
    Ok(block)
}

/// HMAC-SHA-256 of the message of `parts`.
pub(crate) fn sha256<H: HashEngine<Sha256>>(
    key: &[u8],
    parts: &[&[u8]],
    engine: &mut H,
) -> Result<[u8; 32], H::Stop> {
    let mut code = [0; 8];
    hmac::tag::<Sha256, _>(engine, key, parts.iter().copied(), &mut code)?;
    let mut octets = [0; 32];
    hash::octets(&code, &mut octets);
    code.zeroize();
    Ok(octets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::hmac::{Hmac, Mac};
    use oer_portable_crypto_software_hash::SoftwareHash;

    #[test]
    fn a_code_under_any_key_is_another_implementation_s() {
        for length in [0, 1, 16, 32, 63, 64, 65, 128] {
            let key: std::vec::Vec<_> = (0..length).map(|byte| byte as u8).collect();
            let mut actual = [0; 20];
            let Ok(()) = sha1(
                &key,
                [&b"RSN key "[..], b"normalization"],
                &mut actual,
                &mut SoftwareHash,
            );
            let mut expected = <Hmac<::sha1::Sha1> as Mac>::new_from_slice(&key).unwrap();
            expected.update(b"RSN key normalization");
            assert_eq!(actual[..], expected.finalize().into_bytes()[..]);
            let is = |first: &[u8; 20]| {
                sha1_is(
                    &key,
                    [&b"RSN key normalization"[..]],
                    first,
                    &mut SoftwareHash,
                )
            };
            assert_eq!(is(&actual), Ok(()));
            actual[19] ^= 1;
            assert_eq!(is(&actual), Err(HmacVerifyError::InvalidCode));

            let mut expected = <Hmac<sha2::Sha256> as Mac>::new_from_slice(&key).unwrap();
            expected.update(b"SAE key normalization");
            let expected = expected.finalize().into_bytes();
            let parts: [&[u8]; 2] = [b"SAE key ", b"normalization"];
            let Ok(code) = sha256(&key, &parts, &mut SoftwareHash);
            assert_eq!(code[..], expected[..]);
            let Ok(block) = sha256_key(&key, &mut SoftwareHash);
            let Ok(code) = sha256(&block, &parts, &mut SoftwareHash);
            assert_eq!(code[..], expected[..]);
        }
    }
}
