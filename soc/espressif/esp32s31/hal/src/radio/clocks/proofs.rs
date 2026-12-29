//! What a held module shows of the clocks that a block stands on: each by a guard of the radio's, in the loan
//! that it makes.

/// The PHY module's clocks are held: its module's loan keeps one for its length. Behind them lie the front end and the
/// clocks' low-power side.
///
/// ```compile_fail,E0423
/// use oer_soc_espressif_esp32s31_hal::radio::clocks::WithPhy;
/// let _made = WithPhy(());
/// ```
pub struct WithPhy(());

impl WithPhy {
    /// Of the module that its guard holds.
    pub(in crate::radio) const fn by_its_guard() -> Self {
        Self(())
    }
}

/// A module that lists the clock of Wi-Fi's register bus is held: Wi-Fi's own, whose level lends this
/// ([`WifiOn::over_and_bus`](crate::radio::ieee80211::client::WifiOn::over_and_bus)), or the PHY's calibration, whose
/// loan has it. Behind that clock lie the two words of the PHY's in the MAC's block, which are Wi-Fi's own: the channel's
/// place and the rate of the analog bus. A store without it is lost.
///
/// ```compile_fail,E0423
/// use oer_soc_espressif_esp32s31_hal::radio::clocks::WifiBusHeld;
/// let _made = WifiBusHeld(());
/// ```
pub struct WifiBusHeld(());

impl WifiBusHeld {
    /// Of a module that its guard holds.
    pub(in crate::radio) const fn by_a_module() -> Self {
        Self(())
    }
}

/// The calibration module's clocks are held: the loan of its guard keeps one for its length. The clock of Wi-Fi's
/// register bus is one of them.
pub struct WithCalibration(pub(crate) WifiBusHeld);

impl WithCalibration {
    pub(in crate::radio) const fn by_its_guard() -> Self {
        Self(WifiBusHeld::by_a_module())
    }
}

/// The coexistence module's clocks are held: its guard's loan keeps one for its length.
pub struct WithCoexistence(());

impl WithCoexistence {
    /// Of the module that its guard holds.
    pub(in crate::radio) const fn by_its_guard() -> Self {
        Self(())
    }
}
