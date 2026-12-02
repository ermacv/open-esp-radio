//! Application brownout policy, including the threshold transaction.
//! SOURCE: ESP-IDF 4d59230d `esp_brownout_init`, `brownout_hal_config`.
use crate::{
    Access,
    wait::{BootDeadline, BootWait, Opening},
};
use oer_portable_clock::Clock;

/// The chip's detector cycles, actions and analog threshold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Settings<W> {
    pub interrupt_wait: W,
    pub reset_wait: W,
    pub close_flash: bool,
    pub power_down_rf: bool,
    pub reset_enabled: bool,
    pub system_reset: bool,
}

/// One sampled mode-0 word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mode0<W> {
    pub settings: Settings<W>,
    pub enabled: bool,
}

/// The detector's settings, the threshold's value in its field (made in a
/// const item, so it fits) and the threshold's wait.
pub struct Profile<W, V> {
    pub settings: Settings<W>,
    pub threshold: V,
    pub threshold_wait: BootWait,
}

/// A sourced fixed write series, one event write, or one word sample.
pub trait Registers {
    type Wait: Copy + Eq;
    fn configure_mode0(&mut self, access: Access<'_>, settings: Settings<Self::Wait>);
    fn enable(&mut self, access: Access<'_>);
    fn mode0(&self, access: Access<'_>) -> Mode0<Self::Wait>;
    fn mode1_software(&self, access: Access<'_>) -> bool;
    fn mode1_reset(&self, access: Access<'_>) -> bool;
}

/// The analog bus as the threshold takes it: one field written to its end,
/// each of its two commands in the window of its own wait.
pub trait ThresholdBus {
    /// A field's value in its place.
    type Value: Copy;
    /// A write that did not end, with the byte it stopped at.
    type Fault;
    /// Write `value` to its end: the byte read in `read_wait`'s window, the
    /// field replaced, the byte written in `write_wait`'s.
    ///
    /// # Errors
    ///
    /// A command's window ran out before the write ended.
    fn write_field<C: Clock + ?Sized>(
        &mut self,
        value: Self::Value,
        read_wait: Opening<'_, '_, C>,
        write_wait: Opening<'_, '_, C>,
    ) -> Result<(), Self::Fault>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrownoutFailure<F> {
    /// The threshold's write did not end.
    Threshold(F),
    Readback,
}

/// Configure mode 0, finish the threshold, arm the event and verify policy.
/// The threshold is not read back, matching the original application policy.
///
/// # Errors
///
/// The threshold's write did not end in its wait, or a word read back
/// differs from the profile.
pub fn apply<R, B, C>(
    registers: &mut R,
    bus: &mut B,
    profile: &Profile<R::Wait, B::Value>,
    deadline: &BootDeadline<'_, C>,
) -> Result<(), BrownoutFailure<B::Fault>>
where
    R: Registers,
    B: ThresholdBus,
    C: Clock + ?Sized,
{
    registers.configure_mode0(Access::new(), profile.settings);
    // Two openings of the one threshold wait under the one deadline: the
    // field's read and its write each wait in a window of their own.
    bus.write_field(
        profile.threshold,
        deadline.opening(profile.threshold_wait),
        deadline.opening(profile.threshold_wait),
    )
    .map_err(BrownoutFailure::Threshold)?;
    registers.enable(Access::new());
    // Preserve the original sample and short-circuit read order.
    let mode0 = registers.mode0(Access::new());
    if registers.mode1_software(Access::new())
        && !registers.mode1_reset(Access::new())
        && mode0.enabled
        && mode0.settings == profile.settings
    {
        Ok(())
    } else {
        Err(BrownoutFailure::Readback)
    }
}
