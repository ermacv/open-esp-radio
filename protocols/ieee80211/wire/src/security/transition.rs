//! The word of an access point that its network's transition to WPA3 is over.
//!
//! SOURCE: Wi-Fi Alliance, WPA3 Specification 4.0, 9 (Tables 5 and 6).
//!
//! Received bytes reach this module; nothing here panics on them.

use crate::element::ElementId;

/// What an access point says in Message 3 of the personal modes of its whole network.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PersonalTransition {
    /// Nothing.
    Unsaid,
    /// Every access point of the network has WPA3: a station that came by SAE takes a pre-shared key there
    /// no more.
    Over,
}

/// The octets of the Transition Disable KDE that we write.
pub const TRANSITION_DISABLE_KDE_LEN: usize = 7;

/// The bit of the first octet of the bitmap that is of the personal modes. The others are of modes that
/// nobody has here.
const WPA3_PERSONAL_ONLY: u8 = 1;

const HEADER: [u8; 6] = {
    const BODY_LEN: u8 = crate::encoding::octet::<{ TRANSITION_DISABLE_KDE_LEN - 2 }>();
    [
        ElementId::VENDOR_SPECIFIC.value(),
        BODY_LEN,
        0x50,
        0x6f,
        0x9a,
        0x20,
    ]
};

impl PersonalTransition {
    /// The KDE that says [`Self::Over`].
    pub const fn over() -> [u8; TRANSITION_DISABLE_KDE_LEN] {
        let [id, length, o0, o1, o2, kind] = HEADER;
        [id, length, o0, o1, o2, kind, WPA3_PERSONAL_ONLY]
    }

    /// What the complete element `bytes` says; `None` of another element. The bitmap is of any length,
    /// and what is not there is zero.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let [id, _, body @ ..] = bytes else {
            return None;
        };
        let [0x50, 0x6f, 0x9a, 0x20, bitmap @ ..] = body else {
            return None;
        };
        if ElementId::new(*id) != ElementId::VENDOR_SPECIFIC {
            return None;
        }
        Some(match bitmap.first() {
            Some(first) if first & WPA3_PERSONAL_ONLY != 0 => Self::Over,
            Some(_) | None => Self::Unsaid,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_bit_says_that_the_transition_is_over() {
        let read = PersonalTransition::read;
        assert_eq!(
            PersonalTransition::over(),
            [0xdd, 5, 0x50, 0x6f, 0x9a, 0x20, 1]
        );
        assert_eq!(
            read(&PersonalTransition::over()),
            Some(PersonalTransition::Over)
        );
        // Of a longer bitmap too; other bits, and no bits, say nothing of it.
        assert_eq!(
            read(&[0xdd, 6, 0x50, 0x6f, 0x9a, 0x20, 0x0b, 0]),
            Some(PersonalTransition::Over)
        );
        for unsaid in [
            &[0xdd, 5, 0x50, 0x6f, 0x9a, 0x20, 0x0e][..],
            &[0xdd, 6, 0x50, 0x6f, 0x9a, 0x20, 0, 1],
            &[0xdd, 4, 0x50, 0x6f, 0x9a, 0x20],
        ] {
            assert_eq!(read(unsaid), Some(PersonalTransition::Unsaid));
        }
        for other in [
            &[0xdd, 5, 0x50, 0x6f, 0x9a, 0x2c, 1][..],
            &[0xdd, 5, 0x00, 0x0f, 0xac, 0x20, 1],
            &[48, 5, 0x50, 0x6f, 0x9a, 0x20, 1],
            &[0xdd, 0],
            &[],
        ] {
            assert_eq!(read(other), None);
        }
    }
}
