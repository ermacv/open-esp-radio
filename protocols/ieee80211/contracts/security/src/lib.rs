#![no_std]
#![forbid(unsafe_code)]

//! The IEEE 802.11 installed-protection contract.
//!
//! The secret material a protocol installs and a backend programs has one
//! owner here, apart from the frame codecs: they carry field syntax, never a
//! key. Port, backends, RSN and the cipher of the port's models borrow it; none of them
//! has to depend on another to share it.

/// The affine CCMP-128 temporal-key owner shared by RSN and lower-MAC.
///
/// Installation lends this owner to the port's key write through the
/// key's place (`EmptyKey::install` of the port's contract); its holder
/// keeps it.
/// Hardware programming borrows its bytes and the CCMP that a model runs its AES-128
/// key (`oer_portable_crypto_contracts_engine::Aes128Key`, held inside); there is no
/// cloning or owned byte-extraction API, and `Debug` redacts the material.
/// The byte owner needs no C layout or word alignment: backends encode the
/// borrowed octets into register words instead of casting this object.
///
/// `Drop` zeroizes its storage. Zeroization covers the owner's storage, not
/// copies the compiler may make while moving it.
#[derive(zeroize::Zeroize, zeroize::ZeroizeOnDrop)]
#[must_use]
pub struct Ccmp128Key {
    key: oer_portable_crypto_contracts_engine::Aes128Key,
}

impl Ccmp128Key {
    /// Copy borrowed material directly into a zeroizing owner, without a
    /// by-value array argument or an unowned intermediate array. The source
    /// must itself have a zeroizing owner (PTK, GTK or a derivation buffer).
    pub const fn new(bytes: &[u8; 16]) -> Self {
        Self {
            key: oer_portable_crypto_contracts_engine::Aes128Key::copy_from(bytes),
        }
    }

    /// Erase the material where it lies: for a holder whose place is another's next.
    pub fn erase(&mut self) {
        zeroize::Zeroize::zeroize(self);
    }

    /// Lend material for hardware programming. The owner
    /// remains live while this view is borrowed.
    pub const fn as_bytes(&self) -> &[u8; 16] {
        self.key.as_bytes()
    }

    /// Whether `other` is the same key, in a time that says nothing of where they differ.
    pub fn is(&self, other: &Self) -> bool {
        subtle::ConstantTimeEq::ct_eq(self.as_bytes().as_slice(), other.as_bytes()).into()
    }

    /// Lend the key to an AES-128 engine, for a model of the port that runs
    /// CCMP itself, without a copy a frame.
    pub const fn aes_key(&self) -> &oer_portable_crypto_contracts_engine::Aes128Key {
        &self.key
    }
}

impl core::fmt::Debug for Ccmp128Key {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("Ccmp128Key(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_itself_and_differs_by_any_octet() {
        let key = Ccmp128Key::new(&[7; 16]);
        assert!(key.is(&Ccmp128Key::new(&[7; 16])));
        for octet in 0..16 {
            let mut other = [7; 16];
            other[octet] = 6;
            assert!(!key.is(&Ccmp128Key::new(&other)));
        }
    }
}
