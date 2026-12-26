#![no_std]
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_core_installation::{Input, LiveRuns, Machine};
// The proof that the radio runs is a borrow of the machine: nobody keeps it over a step.
pub fn keeps<'id>(machine: &mut Machine<'id, u8>, permit: &LiveRuns<'id>, now: Instant) {
    #[cfg(ui_reject)]
    let kept = machine.live(permit);
    let _ = machine.step(Input::Turn, now); // ui-error: E0502
    #[cfg(ui_reject)]
    let _ = kept;
    let _ = machine.live(permit);
}
