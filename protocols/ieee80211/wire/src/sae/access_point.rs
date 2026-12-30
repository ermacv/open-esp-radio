//! The access point's side of SAE Authentication frame bodies: a station's
//! Commit as the access point receives it, and what it answers a Commit
//! with besides its own.
//!
//! Received bytes reach this module; nothing here panics on them.

use oer_portable_values_bounded::Length;

use super::{
    ElementIdExtension, Reader, SAE_ANTI_CLOGGING_TOKEN_LEN, SAE_COMMIT_LEN, SAE_COMMIT_VALUES_LEN,
    SAE_CONFIRM_LEN, SAE_FIELD_LEN, SaeCommitValues, SaeField, SaeGroup, SaePwe,
    anti_clogging_token_container_header, contains_offered_group, extension_element_at,
};

/// Why an access point refuses a station's commit before any computation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaeCommitRefusal {
    /// A group other than P-256: status 77 with that group.
    UnsupportedGroup(SaeGroup),
    /// A truncated body, a malformed trailing element or a rejection of the
    /// one group offered: status 1.
    Unspecified,
}

/// A station's commit as the access point receives it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaeReceivedCommit<'a> {
    pub values: SaeCommitValues,
    /// The identifier of the password that the station means, where it names one.
    pub identifier: Option<&'a [u8]>,
    /// The anti-clogging token the station echoed.
    pub token: Option<&'a [u8]>,
    /// The groups the station was refused before this one, an H2E Commit's
    /// Rejected Groups element: little-endian numbers, none when it is empty.
    pub rejected_groups: &'a [u8],
}

impl<'a> SaeReceivedCommit<'a> {
    /// Parse a station's group-19 commit as the vendor's `sae_parse_commit`
    /// does: under hunting and pecking, octets between the group and the
    /// scalar and element are the anti-clogging token when at least
    /// [`SAE_ANTI_CLOGGING_TOKEN_LEN`]; under H2E, a Password Identifier, a
    /// Rejected Groups element and an Anti-Clogging Token Container may follow
    /// the element. Whether the access point has the password that is named, and whether the scalar and element are
    /// valid, is not decided here.
    ///
    /// # Errors
    ///
    /// The refusal the station is told.
    pub fn parse(body: &'a [u8], pwe: SaePwe) -> Result<Self, SaeCommitRefusal> {
        let h2e = pwe == SaePwe::HashToElement;
        let mut reader = Reader::new(body);
        let group = reader.read().map_err(|_| SaeCommitRefusal::Unspecified)?;
        let group = SaeField::from_bytes(group).group();
        if group != SaeGroup::P256 {
            return Err(SaeCommitRefusal::UnsupportedGroup(group));
        }
        let mut token = None;
        let mut rejected_groups = &[][..];
        if !h2e
            && let Some(extra) = reader.remaining().len().checked_sub(SAE_COMMIT_VALUES_LEN)
            && extra >= SAE_ANTI_CLOGGING_TOKEN_LEN
            && let Ok(echoed) = reader.take(extra)
        {
            token = Some(echoed);
        }
        let values = SaeCommitValues::read(&mut reader).ok_or(SaeCommitRefusal::Unspecified)?;
        let mut rest = reader.remaining();
        let mut identifier = None;
        if let Some((named, tail)) = element(rest, ElementIdExtension::PASSWORD_IDENTIFIER) {
            identifier = Some(named);
            rest = tail;
        }
        if h2e {
            // An empty list is none, as the vendor reads it.
            if let Some((groups, tail)) = element(rest, ElementIdExtension::REJECTED_GROUPS)
                && !groups.is_empty()
            {
                if !groups.len().is_multiple_of(SAE_FIELD_LEN) || contains_offered_group(groups) {
                    return Err(SaeCommitRefusal::Unspecified);
                }
                rejected_groups = groups;
                rest = tail;
            }
            if let Some((value, _)) =
                element(rest, ElementIdExtension::ANTI_CLOGGING_TOKEN_CONTAINER)
            {
                token = Some(value);
            }
        }
        Ok(Self {
            values,
            identifier,
            token,
            rejected_groups,
        })
    }
}

/// The extension element `extension` at the start of `bytes`: its value and
/// the bytes after it; `None` when another element or nothing starts there.
fn element(bytes: &[u8], extension: ElementIdExtension) -> Option<(&[u8], &[u8])> {
    let (found, value, tail) = extension_element_at(bytes)?;
    (found == extension).then_some((value, tail))
}

/// The body of an access point's SAE frame: its place, as long as the
/// longest, and its length there.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaeBody {
    octets: [u8; SAE_COMMIT_LEN],
    length: Length<SAE_COMMIT_LEN>,
}

/// The header of the container of a token under H2E.
const CONTAINER: [u8; 3] =
    match anti_clogging_token_container_header(&[0; SAE_ANTI_CLOGGING_TOKEN_LEN]) {
        Some(header) => header,
        None => panic!("the anti-clogging token fits its container"),
    };

const _: () = {
    if SAE_FIELD_LEN + CONTAINER.len() + SAE_ANTI_CLOGGING_TOKEN_LEN > SAE_COMMIT_LEN
        || SAE_CONFIRM_LEN > SAE_COMMIT_LEN
    {
        panic!("an access point's own Commit is its longest SAE body");
    }
};

impl SaeBody {
    /// A refusal that says no more than its status.
    pub const EMPTY: Self = Self {
        octets: [0; SAE_COMMIT_LEN],
        length: Length::ZERO,
    };

    /// `parts`, which are together no longer than a Commit.
    fn of<const N: usize>(parts: [&[u8]; N]) -> Self {
        let mut octets = [0; SAE_COMMIT_LEN];
        let length = crate::encoding::FrameParts(parts).fit(&mut octets);
        Self { octets, length }
    }

    /// The access point's own Commit. It carries no token and no element.
    pub fn commit(values: &SaeCommitValues) -> Self {
        Self::of([
            &SaeGroup::P256.field().to_bytes(),
            &values.scalar,
            &values.element,
        ])
    }

    /// The access point's own Confirm.
    pub fn confirm(confirm: &[u8; SAE_CONFIRM_LEN]) -> Self {
        Self::of([confirm])
    }

    /// The refusal of a Commit of `group`, which it repeats (IEEE Std
    /// 802.11-2024, 12.4.7.3).
    pub fn unsupported_group(group: SaeGroup) -> Self {
        Self::of([&group.field().to_bytes()])
    }

    /// The request to send the Commit again with `token`: after the group,
    /// and under H2E in its container.
    pub fn token(token: &[u8; SAE_ANTI_CLOGGING_TOKEN_LEN], pwe: SaePwe) -> Self {
        Self::of([
            &SaeGroup::P256.field().to_bytes(),
            match pwe {
                SaePwe::HashToElement => &CONTAINER,
                SaePwe::HuntingAndPecking => &[],
            },
            token,
        ])
    }

    /// The body's place and its length there.
    pub const fn bounded(&self) -> (&[u8; SAE_COMMIT_LEN], Length<SAE_COMMIT_LEN>) {
        (&self.octets, self.length)
    }

    /// The body.
    pub fn as_bytes(&self) -> &[u8] {
        self.length.prefix(&self.octets)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{SAE_ELEMENT_LEN, SAE_PRIME_LEN, anti_clogging_token};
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
                    super::super::SaeCommitBeside::nameless(SaePwe::HuntingAndPecking, None),
                    &mut body
                )
                .map(|body| body.len()),
            Ok(SAE_COMMIT_LEN)
        );
        body
    }

    #[test]
    fn a_body_is_the_commit_the_confirm_or_the_refusal_it_was_made_of() {
        assert_eq!(SaeBody::EMPTY.as_bytes(), []);
        assert_eq!(SaeBody::commit(&VALUES).as_bytes(), commit_body());
        let confirm = [0x33; SAE_CONFIRM_LEN];
        assert_eq!(SaeBody::confirm(&confirm).as_bytes(), confirm);
        assert_eq!(
            SaeBody::unsupported_group(SaeGroup::new(0x0201)).as_bytes(),
            [1, 2]
        );
        // The station reads the token it is asked for, by either method.
        let token = [0x5a; SAE_ANTI_CLOGGING_TOKEN_LEN];
        for (pwe, length) in [
            (SaePwe::HuntingAndPecking, 2 + 32),
            (SaePwe::HashToElement, 2 + 3 + 32),
        ] {
            let body = SaeBody::token(&token, pwe);
            assert_eq!(body.as_bytes().len(), length);
            assert_eq!(anti_clogging_token(body.as_bytes(), pwe), Ok(&token[..]));
        }
    }

    #[test]
    fn an_access_point_parses_the_commit_a_station_writes() {
        let token = [0x5a; SAE_ANTI_CLOGGING_TOKEN_LEN];
        let mut body = [0; SAE_COMMIT_LEN + SAE_ANTI_CLOGGING_TOKEN_LEN + 3];

        let len = VALUES
            .encode(
                super::super::SaeCommitBeside::nameless(SaePwe::HuntingAndPecking, None),
                &mut body,
            )
            .unwrap()
            .len();
        let received = SaeReceivedCommit::parse(&body[..len], SaePwe::HuntingAndPecking).unwrap();
        assert_eq!(received.values, VALUES);
        assert_eq!(received.token, None);

        let len = VALUES
            .encode(
                super::super::SaeCommitBeside::nameless(SaePwe::HuntingAndPecking, Some(&token)),
                &mut body,
            )
            .unwrap()
            .len();
        let received = SaeReceivedCommit::parse(&body[..len], SaePwe::HuntingAndPecking).unwrap();
        assert_eq!(received.values, VALUES);
        assert_eq!(received.token, Some(&token[..]));

        let len = VALUES
            .encode(
                super::super::SaeCommitBeside::nameless(SaePwe::HashToElement, Some(&token)),
                &mut body,
            )
            .unwrap()
            .len();
        let received = SaeReceivedCommit::parse(&body[..len], SaePwe::HashToElement).unwrap();
        assert_eq!(received.values, VALUES);
        assert_eq!(received.token, Some(&token[..]));
    }

    #[test]
    fn an_access_point_reads_rejected_groups_and_refuses_bad_bodies() {
        let commit = commit_body();
        let mut body = [0; SAE_COMMIT_LEN + 12];
        body[..SAE_COMMIT_LEN].copy_from_slice(&commit);
        body[SAE_COMMIT_LEN..].copy_from_slice(&[255, 5, 92, 20, 0, 19, 0, 255, 2, 93, 7, 0]);
        // Rejecting group 19 refuses the one group there is.
        let refused = Err(SaeCommitRefusal::Unspecified);
        assert_eq!(
            SaeReceivedCommit::parse(&body, SaePwe::HashToElement),
            refused
        );
        body[SAE_COMMIT_LEN + 5] = 21;
        let received = SaeReceivedCommit::parse(&body, SaePwe::HashToElement).unwrap();
        assert_eq!(received.token, Some(&[7][..]));
        assert_eq!(received.rejected_groups, [20, 0, 21, 0]);

        let mut odd = body;
        odd[SAE_COMMIT_LEN + 1] = 4;
        assert_eq!(
            SaeReceivedCommit::parse(&odd[..SAE_COMMIT_LEN + 6], SaePwe::HashToElement),
            Err(SaeCommitRefusal::Unspecified)
        );
        let mut other_group = commit;
        other_group[0] = 20;
        assert_eq!(
            SaeReceivedCommit::parse(&other_group, SaePwe::HuntingAndPecking),
            Err(SaeCommitRefusal::UnsupportedGroup(SaeGroup::new(20)))
        );
        assert_eq!(
            SaeReceivedCommit::parse(&commit[..SAE_COMMIT_LEN - 1], SaePwe::HuntingAndPecking),
            Err(SaeCommitRefusal::Unspecified)
        );
        // A password identifier is told, whatever the method: who has the passwords refuses it.
        let mut named = [0; SAE_COMMIT_LEN + 4];
        named[..SAE_COMMIT_LEN].copy_from_slice(&commit);
        named[SAE_COMMIT_LEN..].copy_from_slice(&[255, 2, 33, b'x']);
        for pwe in [SaePwe::HuntingAndPecking, SaePwe::HashToElement] {
            let received = SaeReceivedCommit::parse(&named, pwe).unwrap();
            assert_eq!((received.values, received.token), (VALUES, None));
            assert_eq!(received.identifier, Some(&b"x"[..]));
        }
    }

    #[test]
    fn received_commits_never_panic_on_any_short_input() {
        let mut bytes = [0xff_u8; SAE_COMMIT_LEN + 8];
        bytes[0] = 19;
        bytes[1] = 0;
        for length in 0..=bytes.len() {
            for pwe in [SaePwe::HuntingAndPecking, SaePwe::HashToElement] {
                let _ = SaeReceivedCommit::parse(&bytes[..length], pwe);
            }
        }
    }
}
