//! The cold preparation over the journal, and what the MAC's states are not.

extern crate std;

use oer_ip_espressif_wifi_mac_block::MacAddress;
use oer_ip_espressif_wifi_mac_model::words;
use oer_portable_machine_model::{AsWritten, Direction, JournalLog, Unmarked};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_testing_models::regions;
use static_assertions::assert_not_impl_any;

use super::*;
use crate::radio::ieee80211::client::{
    HaltedMac, MacAtRest, OpenMac, PreparedMac, ReadyMac, ResetMac, StartingMac, UnresetMac,
};
use crate::radio::ieee80211::registers::journal::{MacParts, with_mac_parts};
use crate::radio::phy::registers::journal::RadioMemories;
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

impl MacCoexPtiSource for Sources {
    fn mac_coex_pti(&mut self, event: MacCoexEvent) -> MacCoexPti {
        MacCoexPti::from(crate::radio::coex::CoexPtiTable::VENDOR.pti(event.coex_event()))
    }
}
impl MacDelayEntropy for Sources {
    fn mac_delay_random(&mut self) -> u32 {
        3
    }
}

type Log = JournalLog<AsWritten, Unmarked>;

/// How far a MAC came whose ready edge was looked at once.
#[derive(Debug, Eq, PartialEq)]
enum Came {
    Prepared,
    /// Given up.
    Halted,
}

/// The preparation over a fresh journal, every word `fill`: how far the MAC came, and each write to
/// its block, by its offset, with its value.
fn prepared(fill: u32) -> (Came, std::vec::Vec<(Offset, u32)>) {
    let mut log = Log::new(AsWritten);
    let memories = RadioMemories::new(&mut log, fill);
    let answer = with_mac_parts(
        &log,
        memories,
        |parts: MacParts<'_, AsWritten, Unmarked>| {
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
            let starting = ResetMac::for_journal(access).begin_cold_start(&mut walker);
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
    )
    .expect("each memory holds its block's window");
    let writes = log
        .accesses()
        .into_iter()
        .filter(|access| {
            access.region == regions::wifi_mac::REGION && access.direction == Direction::Write
        })
        .map(|access| (access.offset, access.value))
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
    let (first, value) = writes[0];
    assert_eq!(first, words::RX_CONTROL);
    assert_eq!((!value).count_ones(), 1, "its enable alone is cleared");
    assert_eq!(writes[1].0, words::COLD_HANDSHAKE);
    let base = |(offset, _): &(Offset, u32)| *offset == words::RX_BASE;
    assert!(!writes.iter().any(base), "BASE is the ring's to write");
}

/// A MAC that does not start is given up with nothing written behind its request: its walker is off,
/// its core and its banks were never opened, and its block's reset is its way home.
#[test]
fn a_mac_that_does_not_start_is_given_up_as_it_stands() {
    let (answer, writes) = prepared(0);
    assert_eq!(answer, Came::Halted);
    let offsets: std::vec::Vec<_> = writes.iter().map(|(offset, _)| *offset).collect();
    assert_eq!(offsets, [words::RX_CONTROL, words::COLD_HANDSHAKE]);
}
