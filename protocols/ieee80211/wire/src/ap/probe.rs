//! Probe discovery: which received probe requests an access point answers.
//!
//! Received bytes reach this module; it denies every panicking construct.
//! The response is [`crate::beacon::ApBss::write_probe_response`].

use crate::element::ElementId;
use crate::ssid::Ssid;

/// Validate the complete IE stream and require exactly one bounded SSID.
///
/// A received probe request's elements reach this function; it does not
/// panic on them.
pub(super) fn ssid(mut elements: &[u8]) -> Option<&[u8]> {
    let mut found = None;
    while !elements.is_empty() {
        let mut reader = oer_portable_values_wire::Reader::new(elements);
        let &[id, length] = reader.array::<2>().ok()?;
        let rest = reader.remaining();
        let mut reader = oer_portable_values_wire::Reader::new(rest);
        let value = reader.take(usize::from(length)).ok()?;
        let rest = reader.remaining();
        if ElementId::new(id) == ElementId::SSID {
            if found.is_some() || value.len() > 32 {
                return None;
            }
            found = Some(value);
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
