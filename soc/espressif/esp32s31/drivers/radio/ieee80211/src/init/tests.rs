//! The cold preparation over the journal, and what the MAC's states are not.

extern crate std;

use crate::over_journal::at_reset;
use oer_ip_espressif_wifi_mac_block::MacAddress;
use oer_ip_espressif_wifi_mac_block::registers;
use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{Access, Direction, JournalLog, Place, Probe, Unmarked};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::radio::AtTheMac;
use oer_soc_espressif_esp32s31_testing_models::regions;
use static_assertions::assert_not_impl_any;

use super::*;
use crate::client::{
    HaltedMac, MacAtRest, OpenMac, PreparedMac, ReadyMac, ResetMac, StartingMac, UnresetMac,
};
use crate::over_journal::{MacParts, with_mac_parts};
use oer_ip_espressif_wifi_mac_block::receive::{WalkerEdge, WalkerEnabled, WalkerStart};

// The proof of a reset or of a preparation is the MAC itself: one more value of
// a state would be one kept for a later run.
assert_not_impl_any!(UnresetMac: Clone, Copy, Default);
assert_not_impl_any!(ResetMac: Clone, Copy, Default);
assert_not_impl_any!(StartingMac: Clone, Copy, Default);
assert_not_impl_any!(ReadyMac: Clone, Copy, Default);
assert_not_impl_any!(PreparedMac: Clone, Copy, Default);
assert_not_impl_any!(OpenMac: Clone, Copy, Default);
assert_not_impl_any!(HaltedMac: Clone, Copy, Default);
assert_not_impl_any!(MacAtRest: Clone, Copy, Default);
assert_not_impl_any!(WalkerStart<()>: Clone, Copy, Default);
assert_not_impl_any!(WalkerEnabled<()>: Clone, Copy, Default);
assert_not_impl_any!(WalkerEdge<()>: Clone, Copy, Default);

/// A platform that answers the same of everything.
struct Sources;

impl MacDelayEntropy for Sources {
    fn mac_delay_random(&mut self) -> u32 {
        3
    }
}

type Log = JournalLog<FromFacts, Unmarked>;

/// How far a MAC came whose ready edge was looked at once.
#[derive(Debug, Eq, PartialEq)]
enum Came {
    Prepared,
    /// Given up.
    Halted,
}

/// The preparation over a fresh journal, every word `fill`: how far the MAC came, and each write to
/// its block.
fn prepared(fill: u32) -> (Came, std::vec::Vec<Access>) {
    let log = Log::new(FromFacts);
    log.fill(fill);
    let answer = with_mac_parts(
        &log,
        |parts: MacParts<'_, JournalLog<FromFacts, Unmarked>>| {
            let MacParts {
                access, mut walker, ..
            } = parts;
            let config = MacColdStartConfig {
                addresses: oer_ip_espressif_wifi_mac_block::Addresses {
                    station: MacAddress::new([2, 0, 0, 0, 0, 1]),
                    access_point: MacAddress::new([2, 0, 0, 0, 0, 2]),
                },
                slow_clock: SlowClockPeriod::of(oer_portable_values_counter::Hertz::constant::<
                    150_380,
                >())
                .expect("a period"),
            };
            let starting = at_reset(access).begin_cold_start(&mut walker);
            match starting.look() {
                Started::Ready(ready) => {
                    let _prepared = ready.configure(
                        &mut walker,
                        &mut Sources,
                        config,
                        RxUnitsPerInterrupt::Eight,
                    );
                    Came::Prepared
                }
                Started::Pending(starting) => {
                    let _halted = starting.give_up();
                    Came::Halted
                }
            }
        },
    );
    let writes = log
        .accesses()
        .into_iter()
        .filter(|access| {
            access.region == regions::wifi_mac::REGION && access.direction == Direction::Write
        })
        .collect();
    (answer, writes)
}

/// The block's reset leaves the walker on: its enable is cleared before the MAC
/// is asked anything, whether it starts or not.
#[test]
fn the_walker_is_off_before_the_mac_is_asked_to_start() {
    // Every bit set: the walker on, the ready edge there.
    let (answer, writes) = prepared(u32::MAX);
    assert_eq!(answer, Came::Prepared);
    assert!(
        writes[0] == walker_off(u32::MAX),
        "its enable alone is cleared"
    );
    assert_eq!(writes[1].place(), handshake());
    let base = Place::of(|at| walker(at).read_rx_descriptor_base());
    let is_base = |write: &Access| write.place() == base;
    assert!(!writes.iter().any(is_base), "BASE is the ring's to write");
}

type Named<'p> = AtTheMac<'p, Probe>;

fn walker(at: &Probe) -> registers::RxDma<Named<'_>> {
    registers::RxDma::new(Block::hooked(at))
}

/// The place of the word by which the MAC is asked to start.
fn handshake() -> Place {
    Place::of(|at| {
        registers::MacWords::<Named<'_>>::new(Block::hooked(at)).read_cold_handshake_control()
    })
}

/// The store that switches the walker off, over words of `fill`.
fn walker_off(fill: u32) -> Access {
    let log = Log::new(FromFacts);
    log.fill(fill);
    registers::RxDma::<AtTheMac<'_, Log>>::new(Block::hooked(&log)).modify_rx_control(|w| {
        w.set_walker_enable(registers::rx_control::WalkerEnable::Disabled);
    });
    let accesses = log.accesses();
    *accesses.last().expect("a read and a store")
}

/// A MAC that does not start is given up with nothing written behind its request: its walker is off,
/// its core and its banks were never opened, and its block's reset is its way home.
#[test]
fn a_mac_that_does_not_start_is_given_up_as_it_stands() {
    let (answer, writes) = prepared(0);
    assert_eq!(answer, Came::Halted);
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0], walker_off(0));
    assert_eq!(writes[1].place(), handshake());
}
