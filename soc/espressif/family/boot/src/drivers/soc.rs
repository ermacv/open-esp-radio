//! The existing SoC-init boundary, before watchdog takeover and brownout.
use super::{access_control, cores, entropy};
use crate::wait::{Boot, BootDeadline, WaitFailure};
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SocFailure {
    Deadline(WaitFailure),
}

/// The words the SoC's initialization reaches: the harts', the filters' and the generator,
/// which is a device of its own.
pub trait Registers: cores::Registers + access_control::Registers {
    type Generator: entropy::Registers;
    fn generator(&mut self) -> &mut Self::Generator;
}

/// Preserve containment → filters → TRNG and the single initial deadline check.
pub fn initialize<R, C>(
    registers: &mut R,
    profile: &entropy::ProfileOf<R::Generator>,
    deadline: &BootDeadline<'_, C>,
) -> Result<(), SocFailure>
where
    R: Registers,
    C: Clock<Boot> + ?Sized,
{
    if deadline.remaining() == Duration::ZERO {
        return Err(SocFailure::Deadline(WaitFailure::DeadlineExceeded(
            "soc-init",
        )));
    }
    cores::contain(registers);
    access_control::open(registers);
    // The generator runs on for the program, which finds its clock open by the clock's word.
    drop(entropy::start(registers.generator(), profile));
    Ok(())
}
