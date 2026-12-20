//! Application brownout policy, including the threshold transaction.
//! SOURCE: ESP-IDF 4d59230d `esp_brownout_init`, `brownout_hal_config`.
use crate::{
    Access,
    analog::FieldBus,
    wait::{BootDeadline, BootWait},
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

/// The detector's settings, the threshold's value in its field (made in a
/// const item, so it fits) and the threshold's wait.
pub struct Profile<W, V> {
    pub settings: Settings<W>,
    pub threshold: V,
    pub threshold_wait: BootWait,
}

/// A sourced fixed write series, or one event write.
pub trait Registers {
    type Wait: Copy;
    fn configure_mode0(&mut self, access: Access<'_>, settings: Settings<Self::Wait>);
    fn enable(&mut self, access: Access<'_>);
}

/// Configure mode 0, finish the threshold, then arm the event: the
/// vendor's writes in its order, with no read-back
/// (`brownout_hal_config` only writes).
///
/// # Errors
///
/// The threshold's write did not end in its wait: the bus's fault, before
/// the event is armed.
pub fn apply<R, B, C>(
    registers: &mut R,
    bus: &mut B,
    profile: &Profile<R::Wait, B::Value>,
    deadline: &BootDeadline<'_, C>,
) -> Result<(), B::Fault>
where
    R: Registers,
    B: FieldBus,
    C: Clock + ?Sized,
{
    registers.configure_mode0(Access::new(), profile.settings);
    bus.write_field(profile.threshold, deadline.bounded(profile.threshold_wait))?;
    registers.enable(Access::new());
    Ok(())
}
