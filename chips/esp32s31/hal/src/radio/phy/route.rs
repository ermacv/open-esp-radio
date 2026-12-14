//! The HAL's software state beside the PHY's partition for one route: the
//! PHY's registration epoch. No calibration's value is kept here: a
//! calibration that replaces fields is a level of its own, whose take-down
//! writes their known values.

use super::registration::{PhyRegistration, PhyRegistrationEpoch};

/// HAL software state beside the shared PHY partition for one route: the
/// PHY registration epoch.
#[derive(Debug)]
pub struct PhyRouteState {
    registration: PhyRegistration,
}

impl PhyRouteState {
    /// Enter a route with the root's registration counter.
    pub(crate) const fn new(registration: PhyRegistration) -> Self {
        Self { registration }
    }

    /// Leave the route: retire the current registration and return the
    /// counter to the neutral root.
    pub(crate) fn into_registration(self) -> PhyRegistration {
        self.registration.retired()
    }

    /// The registration that currently describes the route's PHY, if any.
    pub(crate) const fn registration_epoch(&self) -> Option<PhyRegistrationEpoch> {
        self.registration.current()
    }

    /// Begin a registration and retire every earlier epoch.
    pub(crate) fn begin_registration_epoch(&mut self) -> PhyRegistrationEpoch {
        self.registration.begin()
    }
}
