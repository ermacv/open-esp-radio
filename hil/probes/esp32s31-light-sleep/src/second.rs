//! Hart 1, which counts in the SRAM with its interrupts masked, and touches nothing else.

use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

oer_soc_espressif_family_contracts_layout::uncached_static! {
    static TURNS: AtomicU32 = AtomicU32::new(0), shared, in "second-turns";
}

/// How often it has gone round.
pub fn turns() -> u32 {
    TURNS.shared().load(SeqCst)
}

/// Count for good.
#[oer_portable_memory_uncached::uncached]
pub fn count() -> ! {
    loop {
        let turns = TURNS.shared();
        turns.store(turns.load(SeqCst).wrapping_add(1), SeqCst);
    }
}
