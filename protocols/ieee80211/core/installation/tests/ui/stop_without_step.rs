#![no_std]
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{RadioPort, Running, StopFrom};
use oer_protocols_ieee80211_core_installation::{Input, Machine, Step};
// A pump stops the port only with the right a `Step::Stop` lends: the
// machine lends it to nothing else.
pub fn pump<'id, P: RadioPort<'id>>(
    machine: &mut Machine<'id, P::Channel>,
    port: &mut P,
    running: Running<'id>,
    now: Instant,
) {
    #[cfg(ui_reject)]
    let _unasked = port.stop(machine.right(), StopFrom::Running(running)); // ui-error: E0599
    #[cfg(not(ui_reject))]
    let Running { .. } = running;
    if let Step::Stop(ask, mut resume) = machine.step(Input::Turn, now) {
        let oer_protocols_ieee80211_core_installation::StopAsk::Running(running) = ask else {
            return;
        };
        let _lent = port.stop(resume.right(), StopFrom::Running(running));
    }
}
