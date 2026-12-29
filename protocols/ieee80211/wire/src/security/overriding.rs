//! RSN overriding: the elements by which an access point shows stronger security beside its RSN element,
//! and how a station names the one that it took.
//!
//! SOURCE: Wi-Fi Alliance, WPA3 Specification 4.0, 15.2 to 15.4 (Tables 7 to 10, the SNonce cookie).
//!
//! Received bytes reach this module; nothing here panics on them.

use crate::element::ElementId;

/// The Wi-Fi Alliance's OUI.
const OUI: [u8; 3] = [0x50, 0x6f, 0x9a];
const RSNE_OVERRIDE: u8 = 0x29;
const RSNE_OVERRIDE_2: u8 = 0x2a;
const RSNXE_OVERRIDE: u8 = 0x2b;
const RSN_SELECTION: u8 = 0x2c;

/// What a station that reads these elements ends its SNonce with (15.3).
pub const SNONCE_COOKIE: [u8; 6] = [0x50, 0x6f, 0x9a, 0, 0, 0x29];

/// Whether `nonce`, a station's, says that it reads these elements: an access point says all of its own in
/// Message 3 to such a one, and to no other (15.3).
pub fn is_reader(nonce: &crate::eapol::Nonce) -> bool {
    nonce.octets().ends_with(&SNONCE_COOKIE)
}

/// The octets of an RSNE Override element of one pairwise cipher, one AKM and a group management cipher.
pub const RSNE_OVERRIDE_LEN: usize = super::rsn::RSN_GROUP_MANAGEMENT_ELEMENT_LEN + 4;
/// The octets of an RSNXE Override element of one octet of capabilities.
pub const RSNXE_OVERRIDE_LEN: usize = 7;

/// The RSNE Override element that says what the RSN element `rsne` does and, behind it, the RSNXE Override
/// element of the first octet of `capabilities`.
pub const fn overriding_elements(
    rsne: [u8; super::rsn::RSN_GROUP_MANAGEMENT_ELEMENT_LEN],
    capabilities: super::rsn::RsnExtendedCapabilities,
) -> [u8; super::OVERRIDING_CAPACITY] {
    const VENDOR: u8 = ElementId::VENDOR_SPECIFIC.value();
    const RSNE_BODY: u8 = crate::encoding::octet::<{ RSNE_OVERRIDE_LEN - 2 }>();
    const RSNXE_BODY: u8 = crate::encoding::octet::<{ RSNXE_OVERRIDE_LEN - 2 }>();
    let [o0, o1, o2] = OUI;
    let [
        _,
        _,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6,
        a7,
        a8,
        a9,
        b0,
        b1,
        b2,
        b3,
        b4,
        b5,
        b6,
        b7,
        b8,
        b9,
        c0,
        c1,
        c2,
        c3,
        c4,
        c5,
    ] = rsne;
    let [first, _, _] = capabilities.to_bytes();
    [
        VENDOR,
        RSNE_BODY,
        o0,
        o1,
        o2,
        RSNE_OVERRIDE,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6,
        a7,
        a8,
        a9,
        b0,
        b1,
        b2,
        b3,
        b4,
        b5,
        b6,
        b7,
        b8,
        b9,
        c0,
        c1,
        c2,
        c3,
        c4,
        c5,
        VENDOR,
        RSNXE_BODY,
        o0,
        o1,
        o2,
        RSNXE_OVERRIDE,
        first,
    ]
}

/// The octets of an RSN Selection element.
pub const RSN_SELECTION_LEN: usize = 7;

/// Which of an access point's elements a station took its RSN parameters from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnVariant {
    Rsne,
    RsneOverride,
    RsneOverride2,
}

impl RsnVariant {
    /// Whether the complete element `bytes` is an RSN Selection element, whatever it names.
    pub const fn is_selection(bytes: &[u8]) -> bool {
        matches!(bytes, [id, _, 0x50, 0x6f, 0x9a, RSN_SELECTION, ..]
            if *id == ElementId::VENDOR_SPECIFIC.value())
    }

    /// The variant that the RSN Selection element `bytes` names; `None` of any other element, of a
    /// variant that nobody defined and of another length.
    pub fn selected(bytes: &[u8]) -> Option<Self> {
        [Self::Rsne, Self::RsneOverride, Self::RsneOverride2]
            .into_iter()
            .find(|variant| variant.selection() == bytes)
    }

    /// The RSN Selection element that names it.
    pub const fn selection(self) -> [u8; RSN_SELECTION_LEN] {
        const BODY_LEN: u8 = crate::encoding::octet::<{ RSN_SELECTION_LEN - 2 }>();
        let [o0, o1, o2] = OUI;
        let variant = match self {
            Self::Rsne => 0,
            Self::RsneOverride => 1,
            Self::RsneOverride2 => 2,
        };
        [
            ElementId::VENDOR_SPECIFIC.value(),
            BODY_LEN,
            o0,
            o1,
            o2,
            RSN_SELECTION,
            variant,
        ]
    }
}

/// An element by which an access point says its RSN parameters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnParameters {
    Rsne,
    RsneOverride,
    RsneOverride2,
    Rsnxe,
    RsnxeOverride,
}

impl RsnParameters {
    /// Each of them, in the order in which they are digested.
    pub const ALL: [Self; 5] = [
        Self::Rsne,
        Self::RsneOverride,
        Self::RsneOverride2,
        Self::Rsnxe,
        Self::RsnxeOverride,
    ];

    /// Which of them the complete element `bytes` is, and what it says: the Information field of an
    /// RSN element or of an RSNXE.
    pub const fn read(bytes: &[u8]) -> Option<(Self, &[u8])> {
        let [id, _, body @ ..] = bytes else {
            return None;
        };
        match ElementId::new(*id) {
            ElementId::RSN => Some((Self::Rsne, body)),
            ElementId::RSNX => Some((Self::Rsnxe, body)),
            ElementId::VENDOR_SPECIFIC => {
                let [0x50, 0x6f, 0x9a, kind, payload @ ..] = body else {
                    return None;
                };
                match *kind {
                    RSNE_OVERRIDE => Some((Self::RsneOverride, payload)),
                    RSNE_OVERRIDE_2 => Some((Self::RsneOverride2, payload)),
                    RSNXE_OVERRIDE => Some((Self::RsnxeOverride, payload)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Whether it stands beside the RSN element or the RSNXE in the place of one.
    pub const fn overrides(self) -> bool {
        match self {
            Self::RsneOverride | Self::RsneOverride2 | Self::RsnxeOverride => true,
            Self::Rsne | Self::Rsnxe => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_element_is_told_by_its_identifier_and_its_type() {
        let read = RsnParameters::read;
        assert_eq!(
            read(&[48, 2, 1, 0]),
            Some((RsnParameters::Rsne, &[1, 0][..]))
        );
        assert_eq!(
            read(&[244, 1, 0x20]),
            Some((RsnParameters::Rsnxe, &[0x20][..]))
        );
        for (kind, is) in [
            (0x29, RsnParameters::RsneOverride),
            (0x2a, RsnParameters::RsneOverride2),
            (0x2b, RsnParameters::RsnxeOverride),
        ] {
            let element = [221, 5, 0x50, 0x6f, 0x9a, kind, 7];
            assert_eq!(read(&element), Some((is, &[7][..])));
            assert!(is.overrides());
        }
        // A selection, another vendor's, one cut short and none.
        for other in [
            &[221, 5, 0x50, 0x6f, 0x9a, 0x2c, 1][..],
            &[221, 5, 0x00, 0x0f, 0xac, 0x29, 1],
            &[221, 3, 0x50, 0x6f, 0x9a],
            &[48],
            &[],
        ] {
            assert_eq!(read(other), None);
        }
    }

    #[test]
    fn a_selection_names_its_variant() {
        for (variant, octet) in [
            (RsnVariant::Rsne, 0),
            (RsnVariant::RsneOverride, 1),
            (RsnVariant::RsneOverride2, 2),
        ] {
            assert_eq!(
                variant.selection(),
                [0xdd, 5, 0x50, 0x6f, 0x9a, 0x2c, octet]
            );
            assert!(RsnVariant::is_selection(&variant.selection()));
            assert_eq!(RsnVariant::selected(&variant.selection()), Some(variant));
        }
        let unknown = [0xdd, 5, 0x50, 0x6f, 0x9a, 0x2c, 3];
        assert!(RsnVariant::is_selection(&unknown));
        assert_eq!(RsnVariant::selected(&unknown), None);
        assert!(!RsnVariant::is_selection(&[
            0xdd, 5, 0x50, 0x6f, 0x9a, 0x2b, 1
        ]));
    }
}
