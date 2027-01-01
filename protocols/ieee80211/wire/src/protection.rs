//! BSS protection fields of the ERP and HT Operation elements.
//!
//! These are the values a BSS advertises; the transmitter's per-PPDU choice
//! of RTS/CTS or CTS-to-self is `oer-protocols-ieee80211-core-upper-mac`'s protection
//! policy.
use crate::element::ElementId;

/// ERP Information element requirements on transmitters.
///
/// Stored as the element's Use_Protection (bit one) and Barker_Preamble_Mode
/// (bit two). NonERP_Present (bit zero) reports membership and is carried
/// separately by an advertising AP.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ErpProtection(ErpInformation);

impl ErpProtection {
    /// No non-ERP station requires protection.
    pub const NONE: Self = Self(ErpInformation::from_bytes([0]));

    /// The requirements of the ERP Information `information`: its
    /// NonERP_Present bit is not kept.
    pub const fn new(information: ErpInformation) -> Self {
        Self(information.with_non_erp(false))
    }

    /// Whatever either of the two asks for.
    pub const fn or(self, other: Self) -> Self {
        Self(
            ErpInformation::from_bytes([0])
                .with_use_protection(self.use_protection() || other.use_protection())
                .with_barker(self.long_preamble_required() || other.long_preamble_required()),
        )
    }

    #[optimize(speed)] pub const fn use_protection(self) -> bool {
        self.0.use_protection()
    }

    /// Barker_Preamble_Mode: DSSS/HR frames use the long preamble.
    pub const fn long_preamble_required(self) -> bool {
        self.0.barker()
    }

    /// The ERP Information field, NonERP_Present clear: the advertiser
    /// sets it ([`ErpInformation::with_non_erp`]).
    pub const fn information(self) -> ErpInformation {
        self.0
    }
}

oer_portable_values_wire::bitfield! {
    /// What the HT Protection field of an HT Operation element says of the
    /// stations around.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.55 (HT Operation element).
    #[derive(Default)]
    pub enum HtProtectionMode: u8 [2] {
        #[default]
        None = 0,
        Nonmember = 1,
        TwentyMhz = 2,
        NonHtMixed = 3,
    }
}

/// Protection bits of HT Operation Information byte one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HtOperationProtection {
    pub mode: HtProtectionMode,
    /// An associated HT station cannot receive HT-greenfield PPDUs.
    pub non_greenfield_present: bool,
}

impl HtOperationProtection {
    /// HT Operation Information byte one: HT Protection in bits 1:0 and
    /// Nongreenfield HT STAs Present in bit 2.
    pub const fn information(self) -> HtProtectionInformation {
        HtProtectionInformation::from_bytes([0])
            .with_mode(self.mode)
            .with_non_greenfield(self.non_greenfield_present)
    }
}

/// Protection facts one AP advertises for its BSS.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ApBssProtection {
    pub non_erp_present: bool,
    pub erp: ErpProtection,
    pub ht: HtOperationProtection,
}

impl ApBssProtection {
    pub const fn erp_information(self) -> ErpInformation {
        self.erp.information().with_non_erp(self.non_erp_present)
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.10 (ERP element: its ERP
    /// Parameters field).
    #[derive(Default)]
    pub struct ErpInformation[1] (little) {
        pub non_erp, with_non_erp: bool = 0..1;
        pub use_protection, with_use_protection: bool = 1..2;
        pub barker, with_barker: bool = 2..3;
    }
}
oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.55 (HT Operation element).
    pub struct HtProtectionInformation[1] (little) {
        pub mode, with_mode: (HtProtectionMode) = 0..2;
        pub non_greenfield, with_non_greenfield: bool = 2..3;
    }
}

/// The ERP elements of a run of information elements, checked once: every
/// element's Length stays within the run and every ERP element carries one
/// octet of ERP Information. Elements of other identifiers stay opaque.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.2.1 (element format: Element ID,
/// Length, body) and 9.4.2.10 (the ERP element: one octet of ERP
/// Parameters).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ErpElements<'a> {
    elements: &'a [u8],
}

/// Information elements whose ERP elements cannot be read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErpElementsError {
    /// An element's Length runs past the elements, or a lone octet trails
    /// them.
    MalformedElements,
    /// An ERP element whose body is not one octet.
    ErpLength,
}

impl<'a> ErpElements<'a> {
    /// Check `elements`, a frame's information elements.
    pub fn parse(elements: &'a [u8]) -> Result<Self, ErpElementsError> {
        let mut remaining = elements;
        while !remaining.is_empty() {
            let (element, rest) = crate::element::Element::split(remaining)
                .ok_or(ErpElementsError::MalformedElements)?;
            if element.id == ElementId::ERP && element.body.len() != 1 {
                return Err(ErpElementsError::ErpLength);
            }
            remaining = rest;
        }
        Ok(Self { elements })
    }

    /// Every ERP element's ERP Information field, in frame order. A BSS
    /// sends one; what repeats mean is the receiver's decision.
    pub fn information(&self) -> impl Iterator<Item = ErpInformation> + 'a {
        let mut remaining = self.elements;
        core::iter::from_fn(move || {
            let (element, rest) = crate::element::Element::split(remaining)?;
            remaining = rest;
            Some(element)
        })
        .filter_map(|element| match (element.id, element.body) {
            (ElementId::ERP, &[information]) => Some(ErpInformation::from_bytes([information])),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests;
