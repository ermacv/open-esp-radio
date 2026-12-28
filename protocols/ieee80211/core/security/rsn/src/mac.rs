//! The codes of this core by its own software engine: HMAC's algorithm is
//! `oer-portable-crypto-modes`'.
use oer_portable_crypto_contracts_engine::hash::{Sha1, Sha256};
use oer_portable_crypto_modes::{
    hash,
    hmac::{self, HmacVerifyError},
};
use oer_portable_crypto_software_hash::SoftwareHash;
use zeroize::Zeroize;

/// The first `N` octets of HMAC-SHA-1 of the message whose pieces `message` gives.
pub(crate) fn sha1<'m, const N: usize>(
    key: &[u8],
    message: impl IntoIterator<Item = &'m [u8]>,
    first: &mut [u8; N],
) {
    let mut code = [0; 5];
    let Ok(()) = hmac::tag::<Sha1, _>(&mut SoftwareHash, key, message, &mut code);
    hash::octets(&code, first);
    code.zeroize();
}

/// Whether `first` is the first octets of HMAC-SHA-1 of the message, compared in constant
/// time.
pub(crate) fn sha1_is<'m, const N: usize>(
    key: &[u8],
    message: impl IntoIterator<Item = &'m [u8]>,
    first: &[u8; N],
) -> bool {
    match hmac::verify::<Sha1, _, N>(&mut SoftwareHash, key, message, first) {
        Ok(()) => true,
        Err(HmacVerifyError::InvalidCode) => false,
    }
}

/// `key` as the block HMAC-SHA-256 takes it: with zeros after it, or its
/// digest when it is longer than a block (RFC 2104, 2). HMAC under the block
/// is HMAC under the key.
pub(crate) fn sha256_key(key: &[u8]) -> [u8; 64] {
    let mut block = [0; 64];
    if key.len() > block.len() {
        let mut digest = [0; 8];
        let Ok(()) = hash::digest::<Sha256, _>(&mut SoftwareHash, [key], &mut digest);
        hash::octets(&digest, &mut block);
        digest.zeroize();
    } else {
        for (target, source) in block.iter_mut().zip(key) {
            *target = *source;
        }
    }
    block
}

/// HMAC-SHA-256 of the message of `parts`.
pub(crate) fn sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut code = [0; 8];
    let Ok(()) = hmac::tag::<Sha256, _>(&mut SoftwareHash, key, parts.iter().copied(), &mut code);
    let mut octets = [0; 32];
    hash::octets(&code, &mut octets);
    code.zeroize();
    octets
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::hmac::{Hmac, Mac};

    #[test]
    fn a_code_under_any_key_is_another_implementation_s() {
        for length in [0, 1, 16, 32, 63, 64, 65, 128] {
            let key: std::vec::Vec<_> = (0..length).map(|byte| byte as u8).collect();
            let mut actual = [0; 20];
            sha1(&key, [&b"RSN key "[..], b"normalization"], &mut actual);
            let mut expected = <Hmac<::sha1::Sha1> as Mac>::new_from_slice(&key).unwrap();
            expected.update(b"RSN key normalization");
            assert_eq!(actual[..], expected.finalize().into_bytes()[..]);
            assert!(sha1_is(&key, [&b"RSN key normalization"[..]], &actual));
            actual[19] ^= 1;
            assert!(!sha1_is(&key, [&b"RSN key normalization"[..]], &actual));

            let mut expected = <Hmac<sha2::Sha256> as Mac>::new_from_slice(&key).unwrap();
            expected.update(b"SAE key normalization");
            let expected = expected.finalize().into_bytes();
            let parts: [&[u8]; 2] = [b"SAE key ", b"normalization"];
            assert_eq!(sha256(&key, &parts)[..], expected[..]);
            assert_eq!(sha256(&sha256_key(&key), &parts)[..], expected[..]);
        }
    }
}
