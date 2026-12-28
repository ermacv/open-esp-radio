//! Owned association RSN/RSNXE elements.
//!
//! Received bytes reach this module; nothing here panics on them.

use super::{RSN_ASSOC_SECURITY_IES_CAPACITY, RsnFrameError};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_wire::element::{Element, ElementId};

/// The RSN element of a station or an access point and the RSNXE after it, if it has one.
///
/// Message 2 echoes a station's exactly, and Message 3 an access point's. They are checked as they are copied,
/// and where the first ends is kept.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnedAssociationSecurityIes<const N: usize = RSN_ASSOC_SECURITY_IES_CAPACITY> {
    bytes: [u8; N],
    rsn_ie: Length<N>,
    length: Length<N>,
}

impl<const N: usize> OwnedAssociationSecurityIes<N> {
    /// A copy of `bytes`, both elements as an Association Request has them.
    ///
    /// # Errors
    ///
    /// As [`Self::try_copy`].
    pub fn try_copy_bytes(bytes: &[u8]) -> Result<Self, RsnFrameError> {
        let (rsn, rsnxe) = Element::split(bytes).ok_or(RsnFrameError::InvalidRsnIe)?;
        Self::try_copy(rsn.bytes, rsnxe)
    }

    /// A copy of the RSN element `rsn_ie` and of `rsnxe`, which is empty when there is none.
    ///
    /// # Errors
    ///
    /// One is not the one element it is given for, or the two do not fit.
    pub fn try_copy(rsn_ie: &[u8], rsnxe: &[u8]) -> Result<Self, RsnFrameError> {
        let is = |octets, id| Element::exact(octets).is_some_and(|element| element.id == id);
        if !is(rsn_ie, ElementId::RSN) {
            return Err(RsnFrameError::InvalidRsnIe);
        }
        if !rsnxe.is_empty() && !is(rsnxe, ElementId::RSNX) {
            return Err(RsnFrameError::InvalidRsnxe);
        }
        let fits = |length| Length::new(length).map_err(|_| RsnFrameError::CapacityExceeded);
        let length = fits(rsn_ie.len().saturating_add(rsnxe.len()))?;
        let mut bytes = [0; N];
        // `length` proves both elements fit the array.
        for (target, source) in bytes.iter_mut().zip(rsn_ie.iter().chain(rsnxe)) {
            *target = *source;
        }
        Ok(Self {
            bytes,
            rsn_ie: fits(rsn_ie.len())?,
            length,
        })
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.length.prefix(&self.bytes)
    }

    pub fn rsn_ie(&self) -> &[u8] {
        self.rsn_ie.prefix(&self.bytes)
    }

    /// Empty when there is none.
    pub fn rsnxe(&self) -> &[u8] {
        let mut octets = self.as_bytes().iter();
        octets.by_ref().take(self.rsn_ie.get()).for_each(drop);
        octets.as_slice()
    }
}
