//! Status and reason codes of management frames.

/// A Status Code: any number, some of them named.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.1.9, Table 9-80 (Status codes).
///
/// A number is no code until it is named one:
///
/// ```compile_fail,E0308
/// use oer_protocols_ieee80211_wire::status::StatusCode;
/// let code: StatusCode = 1;
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct StatusCode(u16);

impl StatusCode {
    /// Successful.
    pub const SUCCESS: Self = Self(0);
    /// Unspecified failure.
    pub const UNSPECIFIED_FAILURE: Self = Self(1);
    /// The responding STA does not support the specified authentication algorithm.
    pub const UNSUPPORTED_AUTH_ALGORITHM: Self = Self(13);
    /// Authentication is rejected because of challenge failure.
    pub const CHALLENGE_FAILURE: Self = Self(15);
    /// Association is denied because the AP is unable to handle additional
    /// associated STAs.
    pub const DENIED_NO_MORE_STAS: Self = Self(17);
    /// Association is denied because the requesting STA does not support
    /// all of the data rates in the BSSBasicRateSet.
    pub const DENIED_RATES: Self = Self(18);
    /// Association request is rejected temporarily; try again later.
    pub const REFUSED_TEMPORARILY: Self = Self(30);
    /// The request has been declined.
    pub const REQUEST_DECLINED: Self = Self(37);
    /// The request has not been successful as one or more parameters have
    /// invalid values.
    pub const INVALID_PARAMETERS: Self = Self(38);
    /// Invalid element: an element whose contents do not meet its
    /// specification.
    pub const INVALID_ELEMENT: Self = Self(40);
    /// Association is denied because the Listen Interval is too large.
    pub const DENIED_LISTEN_INTERVAL_TOO_LARGE: Self = Self(51);
    /// The AKM is none that the access point takes of this station.
    pub const INVALID_AKMP: Self = Self(43);
    /// Invalid PMKID.
    pub const INVALID_PMKID: Self = Self(53);
    /// Anti-clogging token required.
    pub const ANTI_CLOGGING_TOKEN_REQUIRED: Self = Self(76);
    /// Authentication is rejected because the offered finite cyclic group
    /// is not supported.
    pub const UNSUPPORTED_FINITE_CYCLIC_GROUP: Self = Self(77);
    /// Authentication is rejected because the password identifier is unknown.
    pub const UNKNOWN_PASSWORD_IDENTIFIER: Self = Self(123);
    /// SAE authentication uses the hash-to-element password element.
    pub const SAE_HASH_TO_ELEMENT: Self = Self(126);

    /// The code `value`, a named one or not.
    pub const fn new(value: u16) -> Self {
        Self(value)
    }

    /// Its number.
    pub const fn value(self) -> u16 {
        self.0
    }
}

/// A Reason Code: any number, some of them named.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.1.7, Table 9-79 (Reason codes).
///
/// A number is no code until it is named one:
///
/// ```compile_fail,E0308
/// use oer_protocols_ieee80211_wire::status::ReasonCode;
/// let code: ReasonCode = 1;
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct ReasonCode(u16);

impl ReasonCode {
    /// Unspecified reason.
    pub const UNSPECIFIED: Self = Self(1);
    /// The previous authentication is no longer valid.
    pub const PREVIOUS_AUTHENTICATION_INVALID: Self = Self(2);
    /// Deauthenticated because the sending STA is leaving (or has left) the
    /// IBSS or ESS.
    pub const DEAUTH_LEAVING: Self = Self(3);
    /// Disassociated due to inactivity.
    pub const INACTIVITY: Self = Self(4);
    /// Class 2 frame received from a nonauthenticated STA.
    pub const INVALID_CLASS2_FRAME: Self = Self(6);
    /// Class 3 frame received from a nonassociated STA.
    pub const INVALID_CLASS3_FRAME: Self = Self(7);
    /// Disassociated because the sending STA is leaving (or has left) the BSS.
    pub const DISASSOC_LEAVING: Self = Self(8);
    /// The STA requesting (re)association is not authenticated.
    pub const NOT_AUTHENTICATED: Self = Self(9);
    /// 4-way handshake timeout.
    pub const FOUR_WAY_HANDSHAKE_TIMEOUT: Self = Self(15);
    /// Group key handshake timeout.
    pub const GROUP_KEY_HANDSHAKE_TIMEOUT: Self = Self(16);
    /// An element in the 4-way handshake differs from the one in the (Re)Association Request, the Probe
    /// Response or the Beacon frame.
    pub const HANDSHAKE_ELEMENT_MISMATCH: Self = Self(17);
    /// The sender uses no longer the block ack agreement, or another stream or session, that it had
    /// (`END_BA`).
    pub const END_BLOCK_ACK: Self = Self(37);
    /// The sender received frames of a mechanism for which a setup has not been completed: of a block
    /// ack agreement that it does not have (`UNKNOWN_BA`).
    pub const UNKNOWN_BLOCK_ACK: Self = Self(38);
    /// Requested from the peer STA due to timeout.
    pub const TIMEOUT: Self = Self(39);
    /// The PMKID is not valid (`INVALID_PMKID`).
    pub const INVALID_PMKID: Self = Self(49);
    /// The Mobility Domain element is not valid (`INVALID_MDE`).
    pub const INVALID_MDE: Self = Self(50);
    /// The Fast BSS Transition element is not valid (`INVALID_FTE`).
    pub const INVALID_FTE: Self = Self(51);

    /// The code `value`, a named one or not.
    pub const fn new(value: u16) -> Self {
        Self(value)
    }

    /// Its number.
    pub const fn value(self) -> u16 {
        self.0
    }
}
