#![no_std]
use oer_protocols_ieee80211_core_roles_sta::join::authentication::{StaAuthenticationEvent, StaAuthenticationRuntime};

pub fn retry(ready: StaAuthenticationRuntime) {
    let (active, _) = ready.begin_attempt();
    #[cfg(ui_reject)]
    let _ = active.begin_attempt(); // ui-error: E0599
    #[cfg(not(ui_reject))]
    if let StaAuthenticationEvent::Retry { runtime, .. } = active.response_timed_out() {
        let _ = runtime.begin_attempt();
    }
}
