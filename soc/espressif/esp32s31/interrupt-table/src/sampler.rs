//! The sampler of the program counter, for an image of the `profile` class: its row, above every other level of the
//! hart, and what an image makes of it. The timer runs in the image's sessions alone.

pub use oer_soc_espressif_esp32s31_composition::sampler::{Harts, Memory, Opened, Signal};
use oer_soc_espressif_esp32s31_composition::sampler::{Rest, SamplerPart, signal};
use oer_soc_espressif_esp32s31_composition::start::Hart0;
use oer_soc_espressif_esp32s31_hal::peripherals::timer_group::{AlarmParts, Group1};
use oer_soc_espressif_family_interrupt_table::Line;

use crate::{InterruptTable, SampleToken, WakeToken};

/// The samples that wait for the host: 8 s of them at one a millisecond, 128 KiB of an image of this class alone. The
/// console that takes them to the host runs behind the network, and where the radio and the network leave it no time
/// they wait here: a queue of a third of a second lost the ticks of the fullest stretches.
pub const SAMPLES: usize = 8_192;
pub(crate) type SamplePart = SamplerPart<SAMPLES>;

oer_soc_espressif_family_platform_runtime::placed_static! {
    static SAMPLED: Signal = signal::<SAMPLES, SampleToken, WakeToken>(), in critical_data "sampler_signal";
}

/// The sampler over `memory`, which lies in the image's critical data, and `alarm`, at rest: the line of its row
/// opens it ([`Rest::on`]). A tick of `hart` looks at `harts`.
pub fn sampler(
    memory: &'static mut Memory<SAMPLES>,
    alarm: AlarmParts<Group1>,
    row: SampleToken,
    (hart, harts): (&Hart0<InterruptTable>, Harts),
) -> (Rest<SAMPLES>, Line<SampleToken>) {
    let (rest, part) = memory.split(alarm, harts, &SAMPLED);
    (rest, hart.router().bind(row, part))
}
