//! Link-security selection shared by station and access-point protocol code.

/// Data protection of one infrastructure link: what the data path, the
/// hardware key slots and replay admission follow.
///
/// This is deliberately not an ordered strength or preference. A caller
/// selects one variant and candidate/association/data paths must match it
/// exactly; there is no downgrade or mixed WPA/Open fallback. How the keys
/// were established (PSK or SAE) is not part of the link protection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkProtection {
    /// IEEE 802.11 Open System with plaintext data and no RSN element.
    Open,
    /// RSN with CCMP data protection.
    Ccmp,
}

impl LinkProtection {
    /// The Protected Frame subfield of the link's data MPDUs.
    pub const fn frame_protection(self) -> crate::frame::FrameProtection {
        match self {
            Self::Open => crate::frame::FrameProtection::Unprotected,
            Self::Ccmp => crate::frame::FrameProtection::Protected,
        }
    }
}

/// Local management frame protection policy: the MFPC and MFPR an RSN
/// element advertises.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManagementProtection {
    /// Neither MFPC nor MFPR.
    Disabled,
    /// MFPC: management frames are protected when the peer is capable.
    Capable,
    /// MFPC and MFPR: only associations that protect management frames.
    Required,
}

impl ManagementProtection {
    pub const fn capable(self) -> bool {
        !matches!(self, Self::Disabled)
    }

    pub const fn required(self) -> bool {
        matches!(self, Self::Required)
    }
}

/// How an SAE exchange derives its password element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaePwe {
    HuntingAndPecking,
    HashToElement,
}

/// The authentication one RSN association negotiated. Unlike the wire
/// [`rsn::Akm`], an SAE association carries its password element method.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssociationAkm {
    Psk,
    PskSha256,
    Sae(SaePwe),
}

impl AssociationAkm {
    /// The suite the RSN elements name.
    pub const fn akm(self) -> rsn::Akm {
        match self {
            Self::Psk => rsn::Akm::Psk,
            Self::PskSha256 => rsn::Akm::PskSha256,
            Self::Sae(_) => rsn::Akm::Sae,
        }
    }
}

/// One PMKSA identifier.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pmkid([u8; rsn::RSN_PMKID_LEN]);

impl Pmkid {
    /// The identifier of `octets`.
    pub const fn from_octets(octets: [u8; rsn::RSN_PMKID_LEN]) -> Self {
        Self(octets)
    }

    /// Its octets.
    pub const fn octets(&self) -> &[u8; rsn::RSN_PMKID_LEN] {
        &self.0
    }
}

/// The group management cipher protecting group-addressed robust
/// management frames; only the default is implemented.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupManagementCipher {
    BipCmac128,
}

/// Whether this association authenticates the QoS A-MSDU-present bit in CCMP.
/// The decision is fixed once for an association. Its PTK and GTK
/// refer to that association; keys cannot choose an independent mode.
/// Receiving a verified MIC alone does not establish negotiated SPP.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Spp {
    Negotiated,
    NotNegotiated,
}

/// What an RSN association negotiated: its authentication, its management
/// frame protection and the PMKSA it resumes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RsnAssociation {
    pub akm: AssociationAkm,
    /// Authentication of the QoS A-MSDU-present bit for every data key.
    pub spp: Spp,
    /// The group management cipher, present exactly when the association
    /// protects its management frames.
    pub management: Option<GroupManagementCipher>,
    pub pmkid: Option<Pmkid>,
}

/// The security one association negotiated, where station selection and
/// access point admission meet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssociationSecurity {
    Open,
    Rsn(RsnAssociation),
}

impl AssociationSecurity {
    pub const fn link_protection(self) -> LinkProtection {
        match self {
            Self::Open => LinkProtection::Open,
            Self::Rsn(_) => LinkProtection::Ccmp,
        }
    }

    /// Whether the association protects its robust management frames.
    pub const fn protects_management(self) -> bool {
        matches!(
            self,
            Self::Rsn(RsnAssociation {
                management: Some(_),
                ..
            })
        )
    }
}

/// How a link that stands is protected, as the application is told of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkSecurity {
    Open,
    Rsn {
        /// By which its keys were made.
        akm: rsn::Akm,
        /// Whether its robust management frames are protected.
        management: crate::frame::FrameProtection,
    },
}

/// The longest RSN element a BSS advertises here: CCMP, three AKMs, no PMKID
/// and a group management cipher.
pub const RSNE_CAPACITY: usize = rsn::RSN_TRANSITION_ELEMENT_LEN;
/// The longest RSNXE that is written here: three octets of capabilities.
pub const RSNXE_CAPACITY: usize = 5;

/// The longest elements by which a BSS overrides them here: an RSNE Override and an RSNXE Override.
pub const OVERRIDING_CAPACITY: usize =
    overriding::RSNE_OVERRIDE_LEN + overriding::RSNXE_OVERRIDE_LEN;

/// The RSN element and RSNXE a BSS advertises, and what overrides them; the two are empty for an Open
/// BSS. They are at most [`RSNE_CAPACITY`] and [`RSNXE_CAPACITY`] octets, so
/// every frame that carries them has its room by its build.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BssSecurityElements {
    rsne: &'static [u8],
    rsnxe: &'static [u8],
    overriding: &'static [u8],
}

impl BssSecurityElements {
    /// An Open BSS: no RSN element and no RSNXE.
    pub const OPEN: Self = Self {
        rsne: &[],
        rsnxe: &[],
        overriding: &[],
    };

    /// The elements `rsne` and `rsnxe`; `None` when one is too long.
    pub const fn new(rsne: &'static [u8], rsnxe: &'static [u8]) -> Option<Self> {
        if rsne.len() > RSNE_CAPACITY || rsnxe.len() > RSNXE_CAPACITY {
            return None;
        }
        Some(Self {
            rsne,
            rsnxe,
            overriding: &[],
        })
    }

    /// The same with the elements `overriding` that override them, one behind another; `None` when they
    /// are too long.
    pub const fn overridden(self, overriding: &'static [u8]) -> Option<Self> {
        if overriding.len() > OVERRIDING_CAPACITY {
            return None;
        }
        Some(Self { overriding, ..self })
    }

    /// The elements that override the RSN element and the RSNXE: vendor's elements, the last of a frame.
    pub const fn overriding(&self) -> &'static [u8] {
        self.overriding
    }

    /// The RSN element.
    pub const fn rsne(&self) -> &'static [u8] {
        self.rsne
    }

    /// The RSNXE.
    pub const fn rsnxe(&self) -> &'static [u8] {
        self.rsnxe
    }

    /// The data protection the elements announce: an RSN BSS sets Privacy
    /// and carries its RSN element; an Open BSS does neither.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.1.4 (Capability Information field,
    /// Privacy subfield) and 12.6.1.1.1 (an RSNA AP includes the RSNE).
    pub const fn link_protection(&self) -> LinkProtection {
        if self.rsne.is_empty() {
            LinkProtection::Open
        } else {
            LinkProtection::Ccmp
        }
    }
}

pub mod overriding;
pub mod rsn;
pub mod transition;

/// The security elements of the personal access point profiles, as fixed
/// bytes for this crate's frame tests.
#[cfg(test)]
pub(crate) mod test_elements {
    use super::BssSecurityElements;

    /// CCMP group and pairwise ciphers, PSK, no capabilities.
    pub(crate) const WPA2_PERSONAL_RSNE: [u8; 22] = [
        0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
    ];
    /// CCMP group and pairwise ciphers, SAE, MFPC and MFPR, no PMKID and
    /// BIP-CMAC-128.
    pub(crate) const WPA3_PERSONAL_RSNE: [u8; 28] = [
        0x30, 26, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 8, 0xc0, 0,
        0, 0, 0, 0x0f, 0xac, 6,
    ];
    /// SAE hash-to-element.
    pub(crate) const SAE_H2E_RSNXE: [u8; 3] = [244, 1, 0x20];

    pub(crate) const WPA2_PERSONAL: BssSecurityElements =
        BssSecurityElements::new(&WPA2_PERSONAL_RSNE, &[]).unwrap();
    pub(crate) const WPA3_PERSONAL: BssSecurityElements =
        BssSecurityElements::new(&WPA3_PERSONAL_RSNE, &SAE_H2E_RSNXE).unwrap();
}
