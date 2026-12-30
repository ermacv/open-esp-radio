//! What a held module shows of the clocks that a block stands on. Each is a value of this module's own, and a guard
//! of a module lends it ([`Held`]) for as long as the guard is borrowed.

use core::marker::PhantomData;

use oer_ip_espressif_fe_block::registers::clocks as front_end;
use oer_ip_espressif_wifi_bb_block::registers::{clocks as baseband, conditions::Published};
use oer_ip_espressif_wifi_mac_block::registers::clocks as mac;
use oer_portable_machine_mmio::Places;
use oer_portable_machine_mmio::StandsOn;
use oer_soc_espressif_esp32s31_hal::instances;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::clocks as analog_master;
use oer_soc_espressif_esp32s31_ip_modem_lpcon_block::clocks as low_power;

mod sealed {
    /// A proof of this module's, which it alone makes.
    pub trait Proof: 'static {
        fn shown() -> &'static Self;
    }
}

/// The proof `T`, for as long as the guard that showed it is borrowed: a loan of registers keeps it beside them, where
/// a reference would be a word of the loan. Only a guard of the clocks gives one.
///
/// ```compile_fail,E0451
/// use oer_soc_espressif_esp32s31_drivers_radio_clocks::{Held, WithPhy};
/// let _made: Held<'_, WithPhy> = Held { by: core::marker::PhantomData };
/// ```
pub struct Held<'c, T> {
    by: PhantomData<&'c T>,
}

impl<T: sealed::Proof> Held<'_, T> {
    /// Of a module that its guard holds.
    pub(super) const fn by_its_guard() -> Self {
        Self { by: PhantomData }
    }

    /// The proof.
    pub fn proof(&self) -> &T {
        T::shown()
    }

    /// The same proof, for a shorter borrow of whoever keeps it.
    pub const fn lent(&self) -> Held<'_, T> {
        Held { by: PhantomData }
    }
}

/// Nothing is shown beside the PHY module's clocks.
pub struct WithoutCalibration(());

impl sealed::Proof for WithoutCalibration {
    fn shown() -> &'static Self {
        &Self(())
    }
}

impl WithoutCalibration {
    /// Which anybody may say.
    pub const fn alone<'c>() -> Held<'c, Self> {
        Held::by_its_guard()
    }
}

/// The PHY module's clocks are held: its module's loan keeps one for its length. Behind them lie the front end, the
/// analog bus's master and the clocks' low-power side, and the baseband before its receive block, which wants the modem's
/// power state that any hold publishes.
///
/// ```compile_fail,E0423
/// use oer_soc_espressif_esp32s31_drivers_radio_clocks::WithPhy;
/// let _made = WithPhy(());
/// ```
pub struct WithPhy(());

impl sealed::Proof for WithPhy {
    fn shown() -> &'static Self {
        &Self(())
    }
}

/// A module that lists the clock of Wi-Fi's register bus is held: Wi-Fi's own, whose level lends this
/// (the port's `WifiOn::over_and_bus`), or the PHY's calibration, whose
/// loan has it. Behind that clock lie the two words of the PHY's in the MAC's block, which are Wi-Fi's own: the channel's
/// place and the rate of the analog bus. A store without it is lost.
///
/// ```compile_fail,E0423
/// use oer_soc_espressif_esp32s31_drivers_radio_clocks::WifiBusHeld;
/// let _made = WifiBusHeld(());
/// ```
pub struct WifiBusHeld(());

impl WifiBusHeld {
    /// What `shows` says: on the chip that is one of these, over a test's memories any value.
    pub const fn shown<P: Places>(_shows: &impl ShowsWifiBus<P>) -> &Self {
        const SHOWN: WifiBusHeld = WifiBusHeld(());
        &SHOWN
    }

    /// [`Self::shown`], for a loan of registers.
    pub const fn held<'c, P: Places>(_shows: &'c impl ShowsWifiBus<P>) -> Held<'c, Self> {
        Held::by_its_guard()
    }

    /// Of a module that its guard holds.
    pub(super) const fn by_a_module() -> Self {
        Self(())
    }
}

/// The calibration module's clocks are held: the loan of its guard keeps one for its length. The clock of Wi-Fi's
/// register bus is one of them.
pub struct WithCalibration(WifiBusHeld);

impl WithCalibration {
    /// Wi-Fi's register bus is open with it.
    pub const fn wifi_bus(&self) -> &WifiBusHeld {
        &self.0
    }
}

impl sealed::Proof for WithCalibration {
    fn shown() -> &'static Self {
        &Self(WifiBusHeld(()))
    }
}

impl sealed::Proof for WifiBusHeld {
    fn shown() -> &'static Self {
        &Self(())
    }
}

/// The coexistence module's clocks are held: its guard's loan keeps one for its length.
pub struct WithCoexistence(());

impl sealed::Proof for WithCoexistence {
    fn shown() -> &'static Self {
        &Self(())
    }
}

/// A value that shows Wi-Fi's register bus open at the places `P`: on the chip [`WifiBusHeld`], over a test's memories
/// any.
pub trait ShowsWifiBus<P: Places> {}
impl<P: Places, C> ShowsWifiBus<P> for C where P::At<instances::WifiMac>: StandsOn<mac::Bus, C> {}

/// The proofs of the PHY's module and of its calibration's, of a value that shows by itself every clock that the two
/// stand for. On the chip no value does, so there a guard alone gives them; over a test's memories any value does.
///
/// ```compile_fail,E0277
/// use oer_portable_machine_mmio::ChipPlaces;
/// use oer_soc_espressif_esp32s31_drivers_radio_clocks::{WithPhy, every_clock_of_the_phy};
/// fn made(phy: &WithPhy) {
///     let _ = every_clock_of_the_phy::<ChipPlaces, _>(phy);
/// }
/// ```
pub const fn every_clock_of_the_phy<P: Places, C>(
    _shows: &C,
) -> (Held<'_, WithPhy>, Held<'_, WithCalibration>)
where
    P::At<instances::Fe>: StandsOn<front_end::Bus, C>,
    P::At<instances::ModemLpcon>: StandsOn<low_power::Bus, C>,
    P::At<instances::WifiBb>: StandsOn<baseband::Bus, C> + StandsOn<Published, C>,
    P::At<instances::I2cAnaMst>: StandsOn<analog_master::Master, C>,
    C: ShowsWifiBus<P>,
{
    (Held::by_its_guard(), Held::by_its_guard())
}
