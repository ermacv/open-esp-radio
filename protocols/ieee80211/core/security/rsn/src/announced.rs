//! What an access point said of its RSN parameters before a handshake, which its Message 3 has to repeat.

use oer_portable_crypto_contracts_engine::{engines::Engines, hash::Sha256};
use oer_portable_crypto_modes::hash;
use oer_protocols_ieee80211_wire::security::overriding::{RsnParameters, RsnVariant};

/// A digest of every element by which an access point with RSN overriding says its RSN parameters.
///
/// Its Message 3 has to have each that its beacon had, octet for octet (Wi-Fi Alliance, WPA3
/// Specification 4.0, 15.3), and they are too long to be kept of every network that a scan hears.
///
/// **An equal digest stands for equal elements.** The elements go into it by their kind in one fixed
/// order, each whole, with its identifier and its length, so two sets of them cannot give one
/// sequence of octets. Who forges a beacon, to hide the stronger element, has to meet the digest of
/// what the access point itself says in its Message 3: that is a second preimage, of 128 bits, and
/// not a collision, since the other side of it is not the forger's to choose.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RsnParametersDigest([u8; 16]);

impl RsnParametersDigest {
    /// Of those among `elements`, each complete, whatever their order there.
    ///
    /// # Errors
    ///
    /// The engine stopped: what the elements say is not known, and is not to be taken for
    /// nothing.
    pub fn of<'e, E: Engines>(
        elements: impl Iterator<Item = &'e [u8]> + Clone,
        engines: &mut E,
    ) -> Result<Self, E::Stop> {
        let ordered = RsnParameters::ALL.into_iter().flat_map(|wanted| {
            elements.clone().filter(move |element| {
                RsnParameters::read(element).is_some_and(|(is, _)| is == wanted)
            })
        });
        let mut digest = [0; 8];
        hash::digest::<Sha256, _>(engines.hash(), ordered, &mut digest)?;
        let mut first = [0; 16];
        hash::octets(&digest, &mut first);
        Ok(Self(first))
    }
}

/// What a Message 3 has to say of the access point's RSN parameters.
#[derive(Clone, Copy, Debug)]
pub enum AnnouncedParameters<'a> {
    /// The beacon had an RSN element, and an RSNXE unless it is empty here, and nothing that overrides them: neither
    /// has the Message 3. One that has it says that somebody took it out of the beacon.
    Plain { rsn_ie: &'a [u8], rsnxe: &'a [u8] },
    /// It had an element that overrides them.
    Overridden {
        digest: RsnParametersDigest,
        /// Of which of them the station's own elements are: its request and its Message 2 name it.
        taken: RsnVariant,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::{KeyDataUnread, RsnFrameError, parse_gtk_key_data};
    use crate::test_engine::{Unstopped, refusing, software};
    use std::vec::Vec;

    const RSN: [u8; 22] = [
        0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
    ];
    const OVERRIDE: [u8; 26] = [
        0xdd, 24, 0x50, 0x6f, 0x9a, 0x29, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0,
        0x0f, 0xac, 8, 0xc0, 0,
    ];
    const RSNXE_OVERRIDE: [u8; 7] = [0xdd, 5, 0x50, 0x6f, 0x9a, 0x2b, 0x20];
    const GTK: [u8; 24] = [
        0xdd, 22, 0, 0x0f, 0xac, 1, 1, 0, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9,
    ];

    fn digest(elements: &[&[u8]]) -> RsnParametersDigest {
        RsnParametersDigest::of(elements.iter().copied(), &mut software()).done()
    }

    /// What was not computed is neither equal nor another: a Message 3 is not told to have other
    /// parameters than its access point's beacon.
    #[test]
    fn a_stop_at_the_digest_is_no_mismatch() {
        let announced = AnnouncedParameters::Overridden {
            digest: digest(&[&RSN, &OVERRIDE]),
            taken: RsnVariant::RsneOverride,
        };
        let said = [&RSN[..], &OVERRIDE, &GTK].concat();
        assert!(matches!(
            parse_gtk_key_data(&said, announced, None, &mut refusing(0)),
            Err(KeyDataUnread::Engine(_))
        ));
        assert!(parse_gtk_key_data(&said, announced, None, &mut software()).is_ok());
    }

    #[test]
    fn a_digest_is_of_each_element_and_of_nothing_else() {
        let whole = digest(&[&RSN, &OVERRIDE, &RSNXE_OVERRIDE]);
        // Their order in a frame says nothing, and neither do others.
        assert_eq!(whole, digest(&[&RSNXE_OVERRIDE, &GTK, &OVERRIDE, &RSN]));
        let mut second = OVERRIDE;
        second[5] = 0x2a;
        let mut changed = OVERRIDE;
        changed[25] = 1;
        for other in [
            &[&RSN[..], &OVERRIDE][..],
            &[&OVERRIDE, &RSNXE_OVERRIDE],
            &[&RSN, &OVERRIDE, &OVERRIDE, &RSNXE_OVERRIDE],
            &[&RSN, &second, &RSNXE_OVERRIDE],
            &[&RSN, &changed, &RSNXE_OVERRIDE],
            &[],
        ] {
            assert_ne!(whole, digest(other), "{other:?}");
        }
    }

    #[test]
    fn message3_says_what_the_beacon_said_and_no_more() {
        let message3 = |elements: &[&[u8]], announced| {
            let data: Vec<u8> = elements.iter().copied().flatten().copied().collect();
            parse_gtk_key_data(&data, announced, None, &mut software())
                .map(|keys| keys.gtk.key_id().get())
        };
        let plain = AnnouncedParameters::Plain {
            rsn_ie: &RSN,
            rsnxe: &[],
        };
        let overridden = AnnouncedParameters::Overridden {
            digest: digest(&[&RSN, &OVERRIDE]),
            taken: RsnVariant::RsneOverride,
        };
        assert_eq!(message3(&[&RSN, &GTK], plain), Ok(1));
        assert_eq!(message3(&[&GTK, &OVERRIDE, &RSN], overridden), Ok(1));
        // Somebody took the stronger element out of the beacon.
        assert_eq!(
            message3(&[&RSN, &OVERRIDE, &GTK], plain),
            Err(KeyDataUnread::Frame(RsnFrameError::UnexpectedOverride))
        );
        // It was put in there, or changed.
        for said in [
            &[&RSN[..], &GTK][..],
            &[&OVERRIDE, &GTK],
            &[&RSN, &OVERRIDE, &RSNXE_OVERRIDE, &GTK],
        ] {
            assert_eq!(
                message3(said, overridden),
                Err(KeyDataUnread::Frame(RsnFrameError::OverriddenMismatch))
            );
        }
    }
}
