//! What an access point decides of SPP A-MSDUs for a client.
//!
//! The setting is an interface's, one for all its associations: its hardware opens and seals
//! every protected frame of it alike. So an access point advertises SPP only with one mode for
//! all of its clients, and one that does not refuses a peer that requires SPP.

use super::{Spp, SppCapability, SppError};

/// What an access point of `local` agrees with a client of `peer`.
///
/// # Errors
///
/// The two do not go together, or `local` would leave the mode to each client.
pub fn admit_client(local: SppCapability, peer: SppCapability) -> Result<Spp, SppError> {
    match local {
        SppCapability::Capable => Err(SppError::InterfaceRequiresUniformMode),
        SppCapability::NotCapable | SppCapability::Required => local.negotiate(peer),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_access_point_never_admits_mixed_modes() {
        for peer in [
            SppCapability::NotCapable,
            SppCapability::Capable,
            SppCapability::Required,
        ] {
            assert_eq!(
                admit_client(SppCapability::Capable, peer),
                Err(SppError::InterfaceRequiresUniformMode)
            );
        }
        assert_eq!(
            admit_client(SppCapability::Required, SppCapability::NotCapable),
            Err(SppError::LocalRequiresSupport)
        );
        assert_eq!(
            admit_client(SppCapability::Required, SppCapability::Capable),
            Ok(Spp::Negotiated)
        );
    }
}
