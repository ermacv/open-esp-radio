//! An application that computes: a task beside the radio's session on the application's level, which holds that
//! level for a stretch, rests as long and computes again. What waits for a turn of the level, a tuning among it,
//! waits behind a stretch.

use core::sync::atomic::{AtomicU32, Ordering};

use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Duration;

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The microseconds of a stretch; zero: it only rests.
    static STRETCH: AtomicU32 = AtomicU32::new(0), in critical_data "port_probe_work";
}

/// How often a task that rests looks whether it is to compute.
const LOOKS: Duration = Duration::from_millis(1);

/// Compute `micros` at a stretch from the next look on; zero: no more.
pub(crate) fn computes(micros: u32) {
    STRETCH.store(micros, Ordering::SeqCst);
}

/// The task. It never ends.
pub(crate) async fn work(timer: impl Timer) -> ! {
    loop {
        let stretch = Duration::from_micros(STRETCH.load(Ordering::SeqCst).into());
        let began = timer.now();
        let rests = if stretch == Duration::ZERO {
            LOOKS
        } else {
            while timer.now().saturating_duration_since(began) < stretch {}
            stretch
        };
        match timer.deadline_after(rests) {
            Ok(at) => timer.wait_until(at).await,
            Err(_) => core::future::pending().await,
        }
    }
}
