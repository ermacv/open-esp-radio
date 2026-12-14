//! The PHY module: the level of a taken PHY, the hold of its modem clocks.
//!
//! A PHY is taken from its module. [`RadioDomain::take_phy_module`] holds
//! `PERIPH_PHY_MODULE`'s modem clocks (the first write, in the
//! constructor: the modem's register bus is clocked only by that hold) and
//! answers the module with the proof that its clock is on; the module's
//! destructor is the last release. While the module lives it holds the
//! radio's domain and the PHY's right, so nothing else reaches the PHY's
//! registers.
//!
//! The clock is on through RF's open state and off through its closed
//! state, which alternate inside the module's life without nesting: a
//! state inside the level, not a level. [`PhyClockOn`] is that state's
//! proof: [`PhyModule::close_clock`] takes it and releases the hold,
//! [`PhyModule::open_clock`] holds again and gives it, and the PHY's
//! registers are lent only against it ([`PhyModule::hardware`],
//! [`PhyModule::loan`]). So a PHY whose module clock is off cannot be
//! written.
//!
//! The proof is made only here:
//!
//! ```compile_fail,E0451
//! use oer_chips_esp32s31_hal::radio::domain::PhyClockOn;
//! fn forge() -> PhyClockOn {
//!     PhyClockOn { _private: () }
//! }
//! ```
//!
//! and a close takes it, so nothing is lent after the close:
//!
//! ```compile_fail,E0382
//! use oer_chips_esp32s31_hal::radio::domain::{PhyClockOn, PhyModule};
//! fn after_close(module: &mut PhyModule<'_>, on: PhyClockOn) {
//!     module.close_clock(on);
//!     let _registers = module.hardware(&on);
//! }
//! ```
use super::{ChipPhy, ModemClockModule, Owed, PhyHardware, PhyLoan, PhyStateRight, PhyTakeDown};
use super::{RadioDomain, SharedRadioState};
use crate::radio::phy::registers::AnalogBus;

/// The proof that the PHY module's modem clocks are held: made only by
/// the module's take and by [`PhyModule::open_clock`], taken by
/// [`PhyModule::close_clock`]. Neither `Copy` nor `Clone`.
#[must_use = "the proof is what lends the PHY's registers"]
pub struct PhyClockOn {
    _private: (),
}

/// A taken PHY's module: the radio's domain and the PHY's right, with the
/// PHY module's modem clocks held from its making to its destructor.
#[must_use = "letting the module go releases the PHY's clocks"]
pub struct PhyModule<'a> {
    radio: &'a mut RadioDomain,
    _right: &'a mut PhyStateRight<ChipPhy>,
    bus: &'a mut AnalogBus,
}

impl RadioDomain {
    /// Take the PHY's module: hold `PERIPH_PHY_MODULE`'s modem clocks
    /// (`modem_clock_module_enable`, from the first `esp_phy_enable`), the
    /// module's first write, and answer the module with the proof that its
    /// clock is on. The monotonic modem ICG maps are ORed in, then only
    /// dependencies no other module holds are switched on.
    pub fn take_phy_module<'a>(
        &'a mut self,
        right: &'a mut PhyStateRight<ChipPhy>,
        bus: &'a mut AnalogBus,
    ) -> (PhyModule<'a>, PhyClockOn) {
        self.acquire_module(ModemClockModule::Phy);
        (
            PhyModule {
                radio: self,
                _right: right,
                bus,
            },
            PhyClockOn { _private: () },
        )
    }

    /// The PHY's registers and route state lent at rest, to the holder of
    /// the PHY's right while no module is taken (a taken module holds the
    /// right): a reading of what a boot or a take-down left. Nothing holds
    /// the modem's clocks for it; the caller clocks the bus it reads.
    pub fn phy_registers_at_rest<'a>(
        &'a mut self,
        _phy: &'a mut PhyStateRight<ChipPhy>,
        bus: &'a mut AnalogBus,
    ) -> PhyHardware<'a> {
        self.phy_hardware(bus)
    }
}

impl<'a> PhyModule<'a> {
    /// A module over a host test's domain, its clock taken as on without
    /// a write: the host's domain has no registers behind it. Its drop
    /// releases a module the accounting does not hold, which writes
    /// nothing.
    #[cfg(test)]
    pub(crate) fn for_host_test(
        radio: &'a mut RadioDomain,
        right: &'a mut PhyStateRight<ChipPhy>,
        bus: &'a mut AnalogBus,
    ) -> (Self, PhyClockOn) {
        (
            Self {
                radio,
                _right: right,
                bus,
            },
            PhyClockOn { _private: () },
        )
    }

    /// RF closed: the PHY module's clocks released
    /// (`modem_clock_module_disable` at the last `esp_phy_disable`); only
    /// dependencies no other module holds are switched off.
    pub fn close_clock(&mut self, _on: PhyClockOn) {
        self.radio.release_module(ModemClockModule::Phy);
    }

    /// The PHY module's clocks held again (a wake's `esp_phy_enable`, or the
    /// take-down's writes): a hold of a module held already changes nothing.
    pub fn open_clock(&mut self) -> PhyClockOn {
        self.radio.acquire_module(ModemClockModule::Phy);
        PhyClockOn { _private: () }
    }

    /// Hold the PHY calibration module's modem clocks for one registration
    /// or wake: ESP-IDF's `phy_module_enable`.
    pub fn enable_calibration_clocks(&mut self, _on: &PhyClockOn) {
        self.radio.acquire_module(ModemClockModule::PhyCalibration);
    }

    /// Release the PHY calibration module's modem clocks after its
    /// registration or wake, whatever its outcome, and at the take-down. A
    /// module not held changes nothing.
    pub fn release_calibration_clocks(&mut self) {
        self.radio.release_module(ModemClockModule::PhyCalibration);
    }

    /// Lend the PHY's registers and route state, against the clock's proof.
    pub fn hardware(&mut self, _on: &PhyClockOn) -> PhyHardware<'_> {
        self.radio.phy_hardware(self.bus)
    }

    /// Lend the PHY's registers with the powered temperature sensor beside
    /// them, against the clock's proof.
    pub fn sensed<'h>(
        &'h mut self,
        on: &PhyClockOn,
        sensor: &'h crate::peripherals::temperature_sensor::PoweredTemperature<'_>,
    ) -> crate::system::owner::SensedHardware<'h> {
        crate::system::owner::SensedHardware::new(self.hardware(on), sensor.reader())
    }

    /// Lend the PHY's registers with the grant-protect request, against the
    /// clock's proof.
    pub fn loan(&mut self, _on: &PhyClockOn) -> PhyLoan<'_> {
        self.radio.phy_loan(self.bus)
    }

    /// The radio's domain, reached through the module: what it lends needs
    /// the PHY's right, which the module holds.
    pub fn radio(&mut self) -> &mut RadioDomain {
        self.radio
    }

    /// The PHY's registers and route state for a channel operation, lent
    /// against the clock's proof.
    pub(crate) fn parts_mut(
        &mut self,
        _on: &PhyClockOn,
    ) -> (
        &mut crate::radio::phy::RadioPhyRegisters,
        &mut super::PhyRouteState,
        &mut AnalogBus,
    ) {
        let (registers, restore) = self.radio.phy_parts_mut();
        (registers, restore, self.bus)
    }

    /// End the PHY's obligations, its take-down's part in this domain: the
    /// grant-protect request is withdrawn where it is programmed, and the
    /// restore slot answers what must be restored, with the saved fields,
    /// and holds none after it. The caller writes it back. No wait and no
    /// refusal.
    pub fn end_obligations(&mut self) -> Owed {
        let SharedRadioState {
            registers,
            phy,
            phy_grant_protected,
            ..
        } = &mut self.radio.state;
        if *phy_grant_protected {
            crate::radio::coex::PhyGrantProtect::new(
                crate::radio::modem::CoexGrantTimerRegisters::new(
                    &mut registers.coexistence.phy_grant_protect_timer,
                ),
                super::CoexPtiTable::VENDOR.pti(crate::radio::coex::PHY_GRANT_PROTECT_EVENT),
                phy_grant_protected,
            )
            .withdraw();
        }
        phy.take_owed()
    }

    /// Record what the PHY's take-down's bounded writes did, as the last
    /// take-down's.
    pub fn record_take_down(&mut self, record: PhyTakeDown) {
        self.radio.state.last_phy_take_down = Some(record);
    }
}

impl Drop for PhyModule<'_> {
    /// The module's last release: `PERIPH_PHY_MODULE`'s modem clocks, where
    /// a close left them held or the take-down held them again.
    fn drop(&mut self) {
        self.radio.release_module(ModemClockModule::Phy);
    }
}

#[cfg(test)]
mod tests {
    use super::{ModemClockModule, PhyModule};

    /// A module the accounting does not hold: its close and its drop
    /// release nothing, and it stays free.
    #[test]
    fn a_module_not_held_closes_and_drops_without_a_write() {
        let mut radio = super::super::tests::radio_domain();
        let mut right = super::PhyStateRight::issued();
        let mut bus = super::super::tests::host_bus();
        {
            let (mut module, on) = PhyModule::for_host_test(&mut radio, &mut right, &mut bus);
            module.close_clock(on);
        }
        assert!(!radio.module_held(ModemClockModule::Phy));
        right.returned();
        let _parts = radio.into_parts();
    }
}
