//! What the probe does to the MAC behind the port's back, and its look at memory behind a stop.

use core::ptr;

use oer_hil_services_wifi_port::{Disturbance, Disturbed, LOOKS, Looks, MemoryWatched};
use oer_ip_espressif_wifi_mac_block::registers::cca_control;
use oer_portable_machine_mmio::Instance;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_root::instances::WifiMac;

use crate::memory::of_the_hardware;
use crate::radio::DataTimer;

/// Write `CCA_CONTROL` of the running MAC.
pub(crate) fn disturbs(by: Disturbance) -> Disturbed {
    /// The pair by which a chain has no end.
    const PAIR: u32 = 3 << 14;
    let at = ptr::with_exposed_provenance_mut::<u32>(
        const { <WifiMac as Instance>::BASE + cca_control::OFFSET },
    );
    // SAFETY: a word of the MAC's block, aligned to four octets, which a read does not change; the caller's radio runs.
    let before = unsafe { at.read_volatile() };
    let (bits, value) = match by {
        Disturbance::Held => (cca_control::FORCE_MASK, cca_control::FORCE_MASK),
        Disturbance::Free => (cca_control::FORCE_MASK, 0),
        Disturbance::NoEnd => (PAIR, 2 << 14),
        Disturbance::Ends => (PAIR, 0),
    };
    // SAFETY: the same word, by which the MAC reaches no memory. It is the port's, whose one task is this one: nobody is
    // between the read and the write. The port changes the word by its fields and decides nothing by what it reads there.
    unsafe { at.write_volatile((before & !bits) | value) };
    Disturbed::Written {
        before,
        // SAFETY: the same word.
        behind: unsafe { at.read_volatile() },
    }
}

/// The words of a place, its address and its octets, each by its own.
fn words([at, octets]: [usize; 2]) -> impl Iterator<Item = *mut u32> {
    (0..octets / 4).map(move |word| ptr::with_exposed_provenance_mut::<u32>(at).wrapping_add(word))
}

fn read(at: *mut u32) -> u32 {
    // SAFETY: a word of one of the statics of [`of_the_hardware`], whose words alone come here.
    unsafe { at.read_volatile() }
}

/// Of the buffers and the tables of a radio at rest, the words that somebody writes within a second.
///
/// The buffers are filled with a pattern. The tables are read alone, for a ring at rest keeps their links: one that changed
/// counts as one word.
pub(crate) async fn memory(look: Looks, timer: &DataTimer<'_>) -> MemoryWatched {
    const PATTERN: u32 = 0xa5c3_3c5a;
    /// Behind the pattern.
    const AT: [Duration; LOOKS] = [
        Duration::ZERO,
        Duration::from_millis(1),
        Duration::from_millis(20),
        Duration::from_secs(1),
    ];
    let (buffers, tables) = of_the_hardware();
    for at in words(buffers) {
        // SAFETY: a word of the buffers' static. The radio is at rest: its stop brought every buffer home, whose octets
        // mean nothing until somebody writes them again, and nobody of this task reads one meanwhile.
        unsafe { at.write_volatile(PATTERN) };
    }
    let sums = tables.map(sum);
    let filled = timer.now();
    if look == Looks::AtOneSpoiled
        && let Some(at) = words(buffers).nth(1_000)
    {
        // SAFETY: as above.
        unsafe { at.write_volatile(!PATTERN) };
    }
    let mut changed = [0; LOOKS];
    for (changed, behind) in changed.iter_mut().zip(AT) {
        if let Some(until) = filled.checked_add(behind) {
            timer.wait_until(until).await;
        }
        let written = words(buffers).filter(|at| read(*at) != PATTERN).count();
        let tables = tables
            .into_iter()
            .zip(sums)
            .filter(|(table, before)| sum(*table) != *before)
            .count();
        *changed = u32::try_from(written.saturating_add(tables)).unwrap_or(u32::MAX);
    }
    let [[_, octets], [_, one], [_, other]] = [buffers, tables[0], tables[1]];
    MemoryWatched::Watched {
        words: u32::try_from(
            (octets / 4)
                .saturating_add(one / 4)
                .saturating_add(other / 4),
        )
        .unwrap_or(u32::MAX),
        changed,
    }
}

/// FNV-1a over the words of a table.
fn sum(table: [usize; 2]) -> u32 {
    words(table).fold(0x811c_9dc5, |sum, at| {
        (sum ^ read(at)).wrapping_mul(0x0100_0193)
    })
}
