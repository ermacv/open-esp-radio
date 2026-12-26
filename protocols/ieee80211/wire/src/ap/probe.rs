//! Probe discovery: which received probe requests an access point answers.
//!
//! Received bytes reach this module; it denies every panicking construct.
//! The response is [`crate::beacon::ApBss::write_probe_response`].

use crate::element::{Element, ElementId};
use crate::management::MAX_SSID_LEN;
use crate::ssid::Ssid;

/// Validate the complete IE stream and require exactly one bounded SSID.
///
/// A received probe request's elements reach this function; it does not
/// panic on them.
pub(super) fn ssid(mut elements: &[u8]) -> Option<&[u8]> {
    let mut found = None;
    while !elements.is_empty() {
        let (element, rest) = Element::split(elements)?;
        if element.id == ElementId::SSID {
            if found.is_some() || element.body.len() > MAX_SSID_LEN {
                return None;
            }
            found = Some(element.body);
        }
        elements = rest;
    }
    found
}

/// Whether a probe request's `requested` SSID, received bytes, asks for the
/// network `advertised`: by its name or by the wildcard.
pub fn matches_ssid(advertised: &Ssid, requested: &[u8]) -> bool {
    requested.is_empty() || requested == advertised.as_bytes()
}

#[cfg(test)]
mod tests;
