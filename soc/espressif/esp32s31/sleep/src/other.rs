//! The other hart, for the length of a sleep.

use oer_ip_espressif_systimer_access_order::Stepped;
use oer_portable_memory_hand_over::{Answer, Held, Holder};
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::system::root::Hart1Parts;

/// What shows that hart 1 reads nothing of the memory whose clock a sleep takes.
pub enum Other<'a> {
    /// It was never started.
    NeverStarted(&'a Hart1Parts),
    /// It rests, and reads one word of the SRAM until it is let go. The caller saw that no task of its own hart was woken since.
    Held(&'a Held<'a, Stepped>),
}

/// How long hart 1 is waited for, from its line's raise to its answer. It stands in its wait then, and answers as its first
/// step awake, so a wait that runs out says that it has just gone to work.
pub const ANSWER: Duration = Duration::from_micros(50);

/// Hold the other hart still: none where it does not rest, has work, or has not answered within [`ANSWER`]. `tells` raises its line.
///
/// It is called with the interrupts masked, and behind it the caller looks once more whether a task of its own hart was woken: the other
/// may have done so right before it rested.
pub fn held<'h>(
    holder: &'h mut Holder<'_, Stepped>,
    tells: impl FnOnce(),
    clock: &impl Clock,
) -> Option<Held<'h, Stepped>> {
    let mut question = holder.ask()?;
    tells();
    let asked = clock.now();
    loop {
        match question.answer() {
            Answer::Held(held) => return Some(held),
            Answer::No => return None,
            Answer::Waits(waits) => question = waits,
        }
        if ANSWER.is_shorter_than(clock.now().saturating_duration_since(asked)) {
            return question.take_back();
        }
    }
}
