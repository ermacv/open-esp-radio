//! The service's side of a stateful resource's readiness
//! (`oer_tools_lab_records::readiness`): the recovery it runs, what a
//! driver confirms at its end, and which resources a lease's claims hold
//! and whether they use the air.

use oer_tools_lab_records::claims::{AIR, Claim, STAND, spectrum};
use oer_tools_lab_records::readiness::Emission;

/// A recovery the service runs: bring `resource` to an end state and
/// confirm it with this `generation`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Recovery {
    pub resource: String,
    pub generation: u64,
}

/// What a driver confirmed at the end of a recovery.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Confirmation {
    Ready,
    Unavailable { reason: String, emission: Emission },
}

/// The stateful resources `claims` hold, out of the stand's `stand`.
pub(crate) fn held<'a>(claims: &[Claim], stand: &'a [String]) -> Vec<&'a str> {
    if claims.iter().any(|claim| claim.resource == STAND) {
        return stand.iter().map(String::as_str).collect();
    }
    stand
        .iter()
        .filter(|resource| claims.iter().any(|claim| claim.resource == **resource))
        .map(String::as_str)
        .collect()
}

/// Whether `claims` use the air: the air itself, a frequency range or the
/// whole stand.
pub(crate) fn uses_air(claims: &[Claim]) -> bool {
    claims.iter().any(|claim| {
        claim.resource == AIR || claim.resource == STAND || spectrum::is_range(&claim.resource)
    })
}

#[cfg(test)]
mod tests;
