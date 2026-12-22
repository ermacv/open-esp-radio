//! Who takes part in coexistence, as one affine state per radio client.
//!
//! Splitting the radio issues each client its [`CoexAbsent`]. Entering
//! coexistence turns it into a [`Coexisting`] and leaving turns it back, so
//! a client takes part at most once and `coex_enable` and `coex_disable`
//! cannot be unbalanced. Wi-Fi powers down only while it shows its
//! [`CoexAbsent`]: it cannot power down while it takes part.
//!
//! Coexistence does not depend on Wi-Fi's power: Wi-Fi enables it before
//! its power-up.

use core::marker::PhantomData;

use crate::power::radio::RadioMember;

/// Client `K` takes no part in coexistence.
///
/// Wi-Fi powers down only while it shows this state:
///
/// ```
/// use oer_soc_espressif_esp32s31_hal::radio::domain::{CoexAbsent, RadioDomain, WifiMember};
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{WifiCold, WifiPowered};
///
/// fn leave(
///     radio: &mut RadioDomain,
///     powered: WifiPowered,
///     coex: &CoexAbsent<WifiMember>,
/// ) -> WifiCold {
///     powered.power_down(radio, coex)
/// }
/// ```
///
/// Not while it takes part:
///
/// ```compile_fail,E0308
/// use oer_soc_espressif_esp32s31_hal::radio::domain::{Coexisting, RadioDomain, WifiMember};
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{WifiCold, WifiPowered};
///
/// fn leave(
///     radio: &mut RadioDomain,
///     powered: WifiPowered,
///     coex: &Coexisting<WifiMember>,
/// ) -> WifiCold {
///     powered.power_down(radio, coex)
/// }
/// ```
///
/// And the state cannot be made outside the radio split:
///
/// ```compile_fail,E0451
/// use oer_soc_espressif_esp32s31_hal::radio::domain::{CoexAbsent, WifiMember};
///
/// let _coex: CoexAbsent<WifiMember> = CoexAbsent { _client: core::marker::PhantomData };
/// ```
#[must_use = "a client's coexistence state returns to the radio when it reunites"]
#[derive(Debug)]
pub struct CoexAbsent<K: RadioMember> {
    _client: PhantomData<fn() -> K>,
}

impl<K: RadioMember> CoexAbsent<K> {
    pub(crate) const fn issued() -> Self {
        Self {
            _client: PhantomData,
        }
    }
}

/// Client `K` takes part in coexistence.
#[must_use = "coexistence is left through the shared radio's owner"]
#[derive(Debug)]
pub struct Coexisting<K: RadioMember> {
    _client: PhantomData<fn() -> K>,
}

impl<K: RadioMember> Coexisting<K> {}

impl<K: RadioMember> CoexAbsent<K> {
    /// Enter coexistence.
    pub(crate) const fn enter(self) -> Coexisting<K> {
        let Self { _client } = self;
        Coexisting { _client }
    }
}

impl<K: RadioMember> Coexisting<K> {
    /// Leave coexistence.
    pub(crate) const fn leave(self) -> CoexAbsent<K> {
        let Self { _client } = self;
        CoexAbsent { _client }
    }
}

#[cfg(test)]
mod tests;
