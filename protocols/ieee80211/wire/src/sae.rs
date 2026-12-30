//! SAE Authentication frame bodies: the Commit and Confirm fields as byte
//! values and the extension elements an SAE exchange carries. What a scalar,
//! an element or a confirm value means is the cryptography of
//! `oer-protocols-ieee80211-core-security-rsn`.
//!
//! SOURCE: IEEE Std 802.11-2024, 9.3.3.11, Table 9-70 (Authentication frame
//! body), 12.4.7.3 (Encoding and decoding of SAE Commit messages) and 12.4.7.4
//! (Encoding and decoding of SAE Confirm messages); ESP-IDF
//! `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe`
//! `components/wpa_supplicant/src/common/sae.c` (`sae_write_commit`,
//! `sae_parse_commit`, `sae_write_confirm`).
//!
//! Received bytes reach this module; nothing here panics on them.

use crate::element::{ElementId, ElementIdExtension};
use crate::security::SaePwe;
use oer_portable_values_wire::{Reader, Writer};

/// Octets of the Finite Cyclic Group field that starts an SAE Commit body
/// and of the Send-Confirm field that starts an SAE Confirm body.
///
/// SOURCE: IEEE Std 802.11-2024, 9.3.3.11, Table 9-70 (Authentication
/// frame body: Finite Cyclic Group, Send-Confirm).
pub const SAE_FIELD_LEN: usize = 2;

/// A finite cyclic group, by its number.
///
/// SOURCE: IEEE Std 802.11-2024, 12.4.4.1 (the group numbers of the IANA
/// "Group Description" registry); RFC 5903, group 19.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaeGroup(u16);

impl SaeGroup {
    /// The 256-bit random ECP group, NIST P-256: the only one that this
    /// stack offers and accepts.
    pub const P256: Self = Self(19);

    /// The group that the registry numbers so.
    pub const fn new(number: u16) -> Self {
        Self(number)
    }

    /// The Finite Cyclic Group field that names it.
    pub const fn field(self) -> SaeField {
        SaeField::of(self.0)
    }
}

/// Octets of one group-19 scalar or field element: the length of the P-256
/// prime.
///
/// SOURCE: IEEE Std 802.11-2024, 12.4.7.2 (Data type conversion); RFC 5903,
/// 3.1 (256-bit random ECP group).
pub const SAE_PRIME_LEN: usize = 32;
/// Octets of a group-19 Element field: the x and y coordinates.
pub const SAE_ELEMENT_LEN: usize = 2 * SAE_PRIME_LEN;

/// The x and y coordinates of an ECC group element.
///
/// SOURCE: IEEE Std 802.11-2024, 12.4.7.2.4 (ECC element to octet string:
/// x then y, each the length of the prime).
pub const fn element_coordinates(
    element: &[u8; SAE_ELEMENT_LEN],
) -> Option<(&[u8; SAE_PRIME_LEN], &[u8; SAE_PRIME_LEN])> {
    match (
        element.first_chunk::<SAE_PRIME_LEN>(),
        element.last_chunk::<SAE_PRIME_LEN>(),
    ) {
        (Some(x), Some(y)) => Some((x, y)),
        _ => None,
    }
}

oer_portable_values_wire::bitfield! {
    /// A two-octet little-endian field of an SAE body: the Finite Cyclic
    /// Group, a group of the Rejected Groups element, or the Send-Confirm.
    /// SOURCE: IEEE Std 802.11-2024, 9.4.1.40 (Finite Cyclic Group field),
    /// 9.4.1.35 (Send-Confirm field) and 9.4.2.245 (Rejected Groups
    /// element).
    pub struct SaeField[2] (little) {
        pub value, with_value: {u16} = 0..16;
    }
}

impl SaeField {
    /// The field holding `value`.
    pub const fn of(value: u16) -> Self {
        Self::from_bytes([0; SAE_FIELD_LEN]).with_value(value)
    }

    /// The group that a Finite Cyclic Group field, or one of the Rejected
    /// Groups, names.
    pub const fn group(self) -> SaeGroup {
        SaeGroup::new(self.value())
    }
}
/// An SAE Commit body of group 19 without an anti-clogging token or
/// optional elements: group, scalar and element.
pub const SAE_COMMIT_LEN: usize = SAE_FIELD_LEN + SAE_COMMIT_VALUES_LEN;
/// Octets of the Scalar and Element fields of group 19.
const SAE_COMMIT_VALUES_LEN: usize = SAE_PRIME_LEN + SAE_ELEMENT_LEN;
/// Octets of the Confirm field of group 19: an HMAC-SHA-256 output.
pub const SAE_CONFIRM_FIELD_LEN: usize = 32;
/// An SAE Confirm body: send-confirm and the confirm value.
pub const SAE_CONFIRM_LEN: usize = SAE_FIELD_LEN + SAE_CONFIRM_FIELD_LEN;
/// Octets of an anti-clogging token as the vendor's access point issues it:
/// its index and an HMAC-SHA256 tail. A hunting-and-pecking Commit carries
/// a token of at least this length between its group and its scalar.
///
/// SOURCE: ESP-IDF `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe`
/// `components/wpa_supplicant/src/ap/comeback_token.c`
/// (`auth_build_token_req`) and `src/common/sae.c` (`sae_parse_commit_token`).
pub const SAE_ANTI_CLOGGING_TOKEN_LEN: usize = 32;

/// Why an SAE body does not decode or encode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaeBodyError {
    /// A body of the wrong length or with a malformed trailing element, or
    /// an output too short for the body.
    Malformed,
    /// A Commit of another group.
    UnsupportedGroup(SaeGroup),
}

/// One peer's commit: its scalar and element as byte values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaeCommitValues {
    pub scalar: [u8; SAE_PRIME_LEN],
    pub element: [u8; SAE_ELEMENT_LEN],
}

/// An access point's Commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaeOfferedCommit<'a> {
    pub values: SaeCommitValues,
    /// The identifier of the password that it was made with, of its Password Identifier element; none without one.
    pub identifier: Option<&'a [u8]>,
    /// The groups that it names as rejected, the octets of its Rejected Groups element in their order; empty
    /// without one.
    pub rejected_groups: &'a [u8],
}

impl<'a> SaeOfferedCommit<'a> {
    /// Parse an access point's group-19 commit body. Hunting and pecking
    /// admits nothing after the element. H2E admits a Password Identifier and then one Rejected Groups
    /// element that does not reject group 19 (IEEE Std 802.11-2024, 9.3.3.11 and 12.4.5.4), as the vendor's
    /// `wpa3_check_sae_rejected_groups` does.
    pub fn parse(body: &'a [u8], pwe: SaePwe) -> Result<Self, SaeBodyError> {
        let mut reader = Reader::new(body);
        let group = reader.read().map_err(|_| SaeBodyError::Malformed)?;
        let group = SaeField::from_bytes(group).group();
        if group != SaeGroup::P256 {
            return Err(SaeBodyError::UnsupportedGroup(group));
        }
        let values = SaeCommitValues::read(&mut reader).ok_or(SaeBodyError::Malformed)?;
        let rest = reader.remaining();
        let (identifier, rest) = match (pwe, extension_element_at(rest)) {
            (
                SaePwe::HashToElement,
                Some((ElementIdExtension::PASSWORD_IDENTIFIER, identifier, behind)),
            ) => (Some(identifier), behind),
            _ => (None, rest),
        };
        let rejected_groups = match (pwe, extension_element_at(rest)) {
            _ if rest.is_empty() => &[][..],
            (SaePwe::HashToElement, Some((ElementIdExtension::REJECTED_GROUPS, groups, [])))
                if groups.len().is_multiple_of(2) && !contains_offered_group(groups) =>
            {
                groups
            }
            _ => return Err(SaeBodyError::Malformed),
        };
        Ok(Self {
            values,
            identifier,
            rejected_groups,
        })
    }
}

/// What a station's Commit has beside its values, by the method that its password element was made by.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaeCommitBeside<'a> {
    /// The anti-clogging token that the access point asked for, if it did.
    HuntingAndPecking { token: Option<&'a [u8]> },
    /// The same, and the identifier of the password where that has one, which hunting and pecking knows nothing of
    /// (IEEE Std 802.11-2024, 12.4.4.2.3).
    HashToElement {
        identifier: Option<&'a [u8]>,
        token: Option<&'a [u8]>,
    },
}

impl<'a> SaeCommitBeside<'a> {
    /// What is beside the Commit of a password without an identifier.
    pub const fn nameless(pwe: SaePwe, token: Option<&'a [u8]>) -> Self {
        match pwe {
            SaePwe::HuntingAndPecking => Self::HuntingAndPecking { token },
            SaePwe::HashToElement => Self::HashToElement {
                identifier: None,
                token,
            },
        }
    }
}

impl SaeCommitValues {
    /// The Scalar and Element fields at `reader`.
    fn read(reader: &mut Reader<'_>) -> Option<Self> {
        let scalar = reader.read::<SAE_PRIME_LEN>().ok()?;
        let element = reader.read::<SAE_ELEMENT_LEN>().ok()?;
        Some(Self { scalar, element })
    }

    /// A station's commit body: group, the anti-clogging token of hunting
    /// and pecking, scalar and element, then the Password Identifier and the token's container of H2E, in the
    /// order of IEEE Std 802.11-2024, Table 9-70, and of the vendor's `sae_write_commit`: the body, in the front of
    /// `output`.
    ///
    /// # Errors
    ///
    /// `output` is shorter than the body, or an element cannot hold what it is to have.
    pub fn encode<'o>(
        &self,
        beside: SaeCommitBeside<'_>,
        output: &'o mut [u8],
    ) -> Result<&'o mut [u8], SaeBodyError> {
        const NOTHING: &[u8] = &[];
        let element = |extension, value: Option<&[u8]>| match value {
            Some(value) => extension_header(extension, value).map(Some),
            None => Some(None),
        };
        let (before, identifier, token) = match beside {
            SaeCommitBeside::HuntingAndPecking { token } => (token, None, None),
            // A token without an octet is none, as the vendor writes it.
            SaeCommitBeside::HashToElement { identifier, token } => {
                (None, identifier, token.filter(|token| !token.is_empty()))
            }
        };
        let headers = [
            element(ElementIdExtension::PASSWORD_IDENTIFIER, identifier),
            element(ElementIdExtension::ANTI_CLOGGING_TOKEN_CONTAINER, token),
        ];
        let [Some(named), Some(contained)] = headers else {
            return Err(SaeBodyError::Malformed);
        };
        let group = SaeGroup::P256.field().to_bytes();
        let parts: [&[u8]; 8] = [
            &group,
            before.unwrap_or(NOTHING),
            &self.scalar,
            &self.element,
            named.as_ref().map_or(NOTHING, |header| header),
            identifier.unwrap_or(NOTHING),
            contained.as_ref().map_or(NOTHING, |header| header),
            token.unwrap_or(NOTHING),
        ];
        let length = parts
            .iter()
            .try_fold(0_usize, |length, part| length.checked_add(part.len()))
            .ok_or(SaeBodyError::Malformed)?;
        let body = output.get_mut(..length).ok_or(SaeBodyError::Malformed)?;
        let mut writer = Writer::new(&mut *body);
        for part in parts {
            writer.write(part).map_err(|_| SaeBodyError::Malformed)?;
        }
        Ok(body)
    }
}

/// The anti-clogging token of a commit refused with status 76: after the
/// group under hunting and pecking, inside its container element under H2E.
pub fn anti_clogging_token(body: &[u8], pwe: SaePwe) -> Result<&[u8], SaeBodyError> {
    let h2e = pwe == SaePwe::HashToElement;
    let mut reader = Reader::new(body);
    reader.u16_le().map_err(|_| SaeBodyError::Malformed)?;
    let rest = reader.remaining();
    if !h2e {
        return Ok(rest);
    }
    match extension_element_at(rest) {
        Some((ElementIdExtension::ANTI_CLOGGING_TOKEN_CONTAINER, token, _)) => Ok(token),
        _ => Err(SaeBodyError::Malformed),
    }
}

/// An SAE Confirm body: its send-confirm and confirm value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaeConfirm<'a> {
    pub send_confirm: u16,
    pub confirm: &'a [u8; SAE_CONFIRM_FIELD_LEN],
}

impl<'a> SaeConfirm<'a> {
    /// Parse a group-19 Confirm body of exactly [`SAE_CONFIRM_LEN`] octets.
    pub fn parse(body: &'a [u8]) -> Result<Self, SaeBodyError> {
        let mut reader = Reader::new(body);
        let send_confirm = reader.u16_le().map_err(|_| SaeBodyError::Malformed)?;
        let confirm = reader
            .array::<SAE_CONFIRM_FIELD_LEN>()
            .map_err(|_| SaeBodyError::Malformed)?;
        if !reader.is_empty() {
            return Err(SaeBodyError::Malformed);
        }
        Ok(Self {
            send_confirm,
            confirm,
        })
    }

    /// The Confirm body of `send_confirm` and `confirm`.
    pub fn encode(self) -> [u8; SAE_CONFIRM_LEN] {
        let mut body = [0; SAE_CONFIRM_LEN];
        for (target, source) in body.iter_mut().zip(
            SaeField::of(self.send_confirm)
                .to_bytes()
                .iter()
                .chain(self.confirm.iter()),
        ) {
            *target = *source;
        }
        body
    }
}

/// The extension element at the start of `bytes`: its Element ID Extension,
/// its value and the bytes after it; `None` when no complete extension
/// element starts there.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.2.1 (General: Element ID, Length,
/// Element ID Extension).
fn extension_element_at(bytes: &[u8]) -> Option<(ElementIdExtension, &[u8], &[u8])> {
    let mut reader = Reader::new(bytes);
    if ElementId::new(reader.u8().ok()?) != ElementId::EXTENSION {
        return None;
    }
    let length = reader.u8().ok()?;
    let mut element = Reader::new(reader.take(usize::from(length)).ok()?);
    let extension = ElementIdExtension::new(element.u8().ok()?);
    Some((extension, element.remaining(), reader.remaining()))
}

/// Whether a Rejected Groups payload of little-endian groups names group 19.
fn contains_offered_group(mut groups: &[u8]) -> bool {
    while let Some((group, rest)) = groups.split_first_chunk::<SAE_FIELD_LEN>() {
        if SaeField::from_bytes(*group).group() == SaeGroup::P256 {
            return true;
        }
        groups = rest;
    }
    false
}

/// The three header octets of an Anti-Clogging Token Container carrying
/// `token`; `None` when the element cannot carry it.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.2.246 (Anti-Clogging Token Container
/// element: Element ID, Length, Element ID Extension, Anti-Clogging Token).
pub const fn anti_clogging_token_container_header(token: &[u8]) -> Option<[u8; 3]> {
    extension_header(ElementIdExtension::ANTI_CLOGGING_TOKEN_CONTAINER, token)
}

/// The three header octets of the element `extension` with `value` behind them; `None` when it cannot hold it.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.2.1.
const fn extension_header(extension: ElementIdExtension, value: &[u8]) -> Option<[u8; 3]> {
    let Some(length) = value.len().checked_add(1) else {
        return None;
    };
    let Ok(length) = oer_portable_values_bounded::Length::<{ u8::MAX as usize }>::new(length)
    else {
        return None;
    };
    Some([
        ElementId::EXTENSION.value(),
        length.to_u8(),
        extension.value(),
    ])
}

pub mod access_point;

#[cfg(test)]
mod tests {
    use super::*;

    const VALUES: SaeCommitValues = SaeCommitValues {
        scalar: [0x11; SAE_PRIME_LEN],
        element: [0x22; SAE_ELEMENT_LEN],
    };

    fn commit_body() -> [u8; SAE_COMMIT_LEN] {
        let mut body = [0; SAE_COMMIT_LEN];
        assert_eq!(
            VALUES
                .encode(
                    SaeCommitBeside::nameless(SaePwe::HuntingAndPecking, None),
                    &mut body
                )
                .map(|body| body.len()),
            Ok(SAE_COMMIT_LEN)
        );
        body
    }

    #[test]
    fn a_commit_is_group_scalar_and_element_and_refuses_other_groups() {
        let mut body = commit_body();
        assert_eq!(&body[..2], &[19, 0]);
        assert_eq!(&body[2..34], &VALUES.scalar);
        assert_eq!(&body[34..], &VALUES.element);
        assert_eq!(
            SaeOfferedCommit::parse(&body, SaePwe::HuntingAndPecking),
            Ok(SaeOfferedCommit {
                values: VALUES,
                identifier: None,
                rejected_groups: &[],
            })
        );
        body[0] = 20;
        assert_eq!(
            SaeOfferedCommit::parse(&body, SaePwe::HuntingAndPecking),
            Err(SaeBodyError::UnsupportedGroup(SaeGroup::new(20)))
        );
        body[0] = 19;
        assert_eq!(
            SaeOfferedCommit::parse(&body[..10], SaePwe::HuntingAndPecking),
            Err(SaeBodyError::Malformed)
        );
        assert_eq!(
            VALUES.encode(
                SaeCommitBeside::nameless(SaePwe::HuntingAndPecking, None),
                &mut [0; SAE_COMMIT_LEN - 1]
            ),
            Err(SaeBodyError::Malformed)
        );
    }

    /// Table 9-70 has the identifier before the token's container; one that no element holds goes nowhere.
    #[test]
    fn an_identifier_goes_behind_the_element_and_before_the_token() {
        let mut body = [0; 400];
        let named = |identifier, token| SaeCommitBeside::HashToElement {
            identifier: Some(identifier),
            token,
        };
        let commit = VALUES
            .encode(named(b"guest", Some(&[7, 8])), &mut body)
            .unwrap();
        assert_eq!(
            &commit[SAE_COMMIT_LEN..],
            b"\xff\x06\x21guest\xff\x03\x5d\x07\x08"
        );
        let commit = VALUES.encode(named(b"guest", None), &mut body).unwrap();
        assert_eq!(&commit[SAE_COMMIT_LEN..], b"\xff\x06\x21guest");
        let offered = SaeOfferedCommit::parse(commit, SaePwe::HashToElement).unwrap();
        assert_eq!(offered.identifier, Some(&b"guest"[..]));
        assert_eq!(offered.values, VALUES);
        assert!(SaeOfferedCommit::parse(commit, SaePwe::HuntingAndPecking).is_err());
        assert_eq!(
            VALUES.encode(named(&[1; 255], None), &mut body),
            Err(SaeBodyError::Malformed)
        );
    }

    #[test]
    fn tokens_sit_where_the_vendor_writes_them() {
        let token = [0xab; 5];
        let mut hunting = [0; 128];
        let length = VALUES
            .encode(
                SaeCommitBeside::nameless(SaePwe::HuntingAndPecking, Some(&token)),
                &mut hunting,
            )
            .unwrap()
            .len();
        assert_eq!(length, SAE_COMMIT_LEN + 5);
        assert_eq!(&hunting[2..7], &token);
        assert_eq!(&hunting[7..39], &VALUES.scalar);

        let mut h2e = [0; 128];
        let length = VALUES
            .encode(
                SaeCommitBeside::nameless(SaePwe::HashToElement, Some(&token)),
                &mut h2e,
            )
            .unwrap()
            .len();
        assert_eq!(length, SAE_COMMIT_LEN + 3 + 5);
        assert_eq!(&h2e[2..34], &VALUES.scalar);
        assert_eq!(&h2e[SAE_COMMIT_LEN..SAE_COMMIT_LEN + 3], &[255, 6, 93]);

        // A status-76 refusal carries the token after the group.
        assert_eq!(
            anti_clogging_token(&[19, 0, 1, 2, 3], SaePwe::HuntingAndPecking),
            Ok(&[1, 2, 3][..])
        );
        assert_eq!(
            anti_clogging_token(&[19, 0, 255, 4, 93, 1, 2, 3], SaePwe::HashToElement),
            Ok(&[1, 2, 3][..])
        );
        assert!(anti_clogging_token(&[19, 0, 1, 2, 3], SaePwe::HashToElement).is_err());
        assert!(anti_clogging_token(&[19, 0, 255, 0, 93], SaePwe::HashToElement).is_err());
        assert!(anti_clogging_token(&[19], SaePwe::HuntingAndPecking).is_err());
    }

    #[test]
    fn an_h2e_commit_admits_only_a_rejected_groups_element_without_19() {
        let mut body = [0; SAE_COMMIT_LEN + 5];
        VALUES
            .encode(
                SaeCommitBeside::nameless(SaePwe::HashToElement, None),
                &mut body,
            )
            .unwrap();
        body[SAE_COMMIT_LEN..].copy_from_slice(&[255, 3, 92, 20, 0]);
        assert_eq!(
            SaeOfferedCommit::parse(&body, SaePwe::HashToElement),
            Ok(SaeOfferedCommit {
                values: VALUES,
                identifier: None,
                rejected_groups: &[20, 0],
            })
        );
        assert_eq!(
            SaeOfferedCommit::parse(&body, SaePwe::HuntingAndPecking),
            Err(SaeBodyError::Malformed)
        );
        // One such element, and nothing behind it.
        let twice = [&body[..], &[255, 3, 92, 21, 0]].concat();
        assert_eq!(
            SaeOfferedCommit::parse(&twice, SaePwe::HashToElement),
            Err(SaeBodyError::Malformed)
        );
        body[SAE_COMMIT_LEN + 3] = 19;
        assert_eq!(
            SaeOfferedCommit::parse(&body, SaePwe::HashToElement),
            Err(SaeBodyError::Malformed)
        );
    }

    #[test]
    fn a_confirm_is_send_confirm_and_its_value_of_exact_length() {
        let confirm = [0x5c; SAE_CONFIRM_FIELD_LEN];
        let body = SaeConfirm {
            send_confirm: 0x0201,
            confirm: &confirm,
        }
        .encode();
        assert_eq!(&body[..2], &[1, 2]);
        assert_eq!(&body[2..], &confirm);
        assert_eq!(
            SaeConfirm::parse(&body),
            Ok(SaeConfirm {
                send_confirm: 0x0201,
                confirm: &confirm,
            })
        );
        assert_eq!(
            SaeConfirm::parse(&body[..SAE_CONFIRM_LEN - 1]),
            Err(SaeBodyError::Malformed)
        );
        let mut long = [0; SAE_CONFIRM_LEN + 1];
        long[..SAE_CONFIRM_LEN].copy_from_slice(&body);
        assert_eq!(SaeConfirm::parse(&long), Err(SaeBodyError::Malformed));
    }

    #[test]
    fn sae_bodies_never_panic_on_any_short_input() {
        let mut bytes = [0xff_u8; SAE_COMMIT_LEN + 8];
        bytes[0] = 19;
        bytes[1] = 0;
        for length in 0..=bytes.len() {
            for pwe in [SaePwe::HuntingAndPecking, SaePwe::HashToElement] {
                let body = &bytes[..length];
                let _ = SaeOfferedCommit::parse(body, pwe);
                let _ = anti_clogging_token(body, pwe);
                let _ = SaeConfirm::parse(body);
            }
        }
    }

    #[test]
    fn a_token_container_header_names_its_length_and_refuses_overflow() {
        assert_eq!(
            anti_clogging_token_container_header(&[0; 32]),
            Some([255, 33, 93])
        );
        assert_eq!(anti_clogging_token_container_header(&[0; 255]), None);
    }
}
