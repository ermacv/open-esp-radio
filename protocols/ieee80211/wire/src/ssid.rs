//! Validated binary IEEE 802.11 service-set identifiers.

use core::fmt;

use crate::management::MAX_SSID_LEN;

/// Binary IEEE 802.11 SSID with its protocol length validated once.
///
/// An SSID is not required to be UTF-8. The same value is shared by station,
/// access-point and scan policy instead of making those roles depend on each
/// other solely for a wire-protocol type.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub struct Ssid {
    bytes: [u8; MAX_SSID_LEN],
    length: oer_portable_values_bounded::Length<MAX_SSID_LEN>,
}

impl Ssid {
    pub fn new(bytes: &[u8]) -> Result<Self, SsidError> {
        if bytes.is_empty() {
            return Err(SsidError::Empty);
        }
        let length = oer_portable_values_bounded::Length::new(bytes.len()).map_err(|_| {
            SsidError::TooLong {
                length: bytes.len(),
                maximum: MAX_SSID_LEN,
            }
        })?;
        let mut stored = [0; MAX_SSID_LEN];
        for (output, input) in stored.iter_mut().zip(bytes) {
            *output = *input;
        }
        Ok(Self {
            bytes: stored,
            length,
        })
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.length.prefix(&self.bytes)
    }

    /// Its length, proven at most [`MAX_SSID_LEN`].
    pub(crate) const fn length(&self) -> oer_portable_values_bounded::Length<MAX_SSID_LEN> {
        self.length
    }

    pub const fn len(&self) -> usize {
        self.length.get()
    }

    pub const fn is_empty(&self) -> bool {
        false
    }
}

impl fmt::Debug for Ssid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Ssid")
            .field("bytes", &self.as_bytes())
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SsidError {
    Empty,
    TooLong { length: usize, maximum: usize },
}

impl fmt::Display for SsidError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("an IEEE 802.11 SSID cannot be empty"),
            Self::TooLong { length, maximum } => write!(
                formatter,
                "IEEE 802.11 SSID contains {length} bytes; the maximum is {maximum}"
            ),
        }
    }
}

impl core::error::Error for SsidError {}

#[cfg(test)]
mod tests;
