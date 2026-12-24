//! The cold preparation over the journal, and what the MAC's states are not.

extern crate std;

use core::future::Future;
use core::task::{Context, Poll, Waker};

use oer_ip_espressif_wifi_mac_block::{TxPowerEntry, TxPowerPair};
use oer_portable_machine_model::{AsWritten, Direction, JournalLog, Unmarked};
use oer_portable_time_model::SkipClock;
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::Offset;
use static_assertions::assert_not_impl_any;

use super::*;
use crate::radio::ieee80211::client::{
    HaltedMac, MacAtRest, OpenMac, PreparedMac, ResetMac, UnresetMac,
};
use crate::radio::ieee80211::dma::receive::{WalkerEdge, WalkerEnabled, WalkerStart};
use crate::radio::ieee80211::registers::journal::{MacParts, with_mac_parts, words};
use crate::radio::phy::registers::journal::RadioMemories;

// The proof of a reset or of a preparation is the MAC itself: one more value of
// a state would be one kept for a later run.
assert_not_impl_any!(UnresetMac: Clone, Copy, Default);
assert_not_impl_any!(ResetMac: Clone, Copy, Default);
assert_not_impl_any!(PreparedMac: Clone, Copy, Default);
assert_not_impl_any!(OpenMac: Clone, Copy, Default);
assert_not_impl_any!(HaltedMac: Clone, Copy, Default);
assert_not_impl_any!(MacAtRest: Clone, Copy, Default);
assert_not_impl_any!(WalkerStart: Clone, Copy, Default);
assert_not_impl_any!(WalkerEnabled: Clone, Copy, Default);
assert_not_impl_any!(WalkerEdge: Clone, Copy, Default);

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
impl MacSlowClockCalibrationSource for Sources {
    fn mac_slow_clock_calibration(&mut self) -> MacSlowClockCalibration {
        MacSlowClockCalibration::Unavailable
    }
}
impl MacTxPowerSource for Sources {
    fn mac_tx_power_pair(&mut self, _entry: TxPowerEntry) -> TxPowerPair {
        TxPowerPair {
            primary: 40,
            alternate: 40,
        }
    }
}

type Log = JournalLog<AsWritten, Unmarked>;

/// The answer of a future whose clock never waits.
fn at_once<T>(future: impl Future<Output = T>) -> T {
    let mut future = core::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(answer) => answer,
        Poll::Pending => panic!("the future waits"),
    }
}

/// The preparation over a fresh journal, every word `fill`: whether the MAC
/// came out prepared, and each write to its block, by its offset, with its
/// value.
fn prepared(fill: u32) -> (Result<(), MacColdStartError>, std::vec::Vec<(Offset, u32)>) {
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
                handshake_deadline: Duration::from_millis(1),
                station_address: [2, 0, 0, 0, 0, 1],
                access_point_address: [2, 0, 0, 0, 0, 2],
            };
            let mac = ResetMac::for_journal(access);
            match at_once(mac.prepare(&mut walker, &mut Sources, &SkipClock::new(), config)) {
                Ok((_mac, _outcome)) => Ok(()),
                Err((_at_rest, error)) => Err(error),
            }
        },
    )
    .expect("each memory holds its block's window");
    let writes = log
        .accesses()
        .into_iter()
        .filter(|access| access.region == words::REGION && access.direction == Direction::Write)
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
    assert_eq!(answer, Ok(()));
    let (first, value) = writes[0];
    assert_eq!(first, words::RX_CONTROL);
    assert_eq!((!value).count_ones(), 1, "its enable alone is cleared");
    assert_eq!(writes[1].0, words::COLD_HANDSHAKE);
    let base = |(offset, _): &(Offset, u32)| *offset == words::RX_BASE;
    assert!(!writes.iter().any(base), "BASE is the ring's to write");
}

/// A MAC that does not start gives no prepared one: it is at rest, its walker
/// off.
#[test]
fn a_mac_that_does_not_start_is_given_back_at_rest() {
    let (answer, writes) = prepared(0);
    assert!(matches!(
        answer,
        Err(MacColdStartError::HandshakeTimedOut { .. })
    ));
    let offsets: std::vec::Vec<_> = writes.iter().map(|(offset, _)| *offset).collect();
    assert_eq!(offsets, [words::RX_CONTROL, words::COLD_HANDSHAKE]);
}
