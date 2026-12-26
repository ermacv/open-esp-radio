//! How long a started chain may be without its end: every bound, and the clock they are judged by.

use oer_ip_espressif_wifi_mac_block::TX_TAIL_BYTES;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_contracts_settle::{Ask, SettleCounter, SettleLimit};
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_counter::{Reading, Ticks};
use oer_protocols_ieee80211_contracts_lower_mac::RemainingLifetime;
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::phy::{HE_SU_MAX_TXTIME, LegacyRate, PhyRate};
use oer_protocols_ieee80211_wire::tsf::TimeUnits;

/// Until when a chain of a queue is without its end, and so what is done at that instant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Bound {
    /// It waits for the air, as far as the device knows: it is taken back then.
    Waits(Instant),
    /// The gate closes: it is taken back now, if it waits still.
    GateCloses,
    /// It was found on the air. Its end does not come any more behind this instant.
    OnAir(Instant),
}

impl Bound {
    /// Of a chain that was started at `now` with `lifetime`.
    ///
    /// The queue's own timeout is the sooner of the two: its edge came within the lifetime, 200 of 200,
    /// so the bound is that and one TU more. SOURCE(esp32s31):
    /// HW_WIFIMAC_TX_TIMEOUT_EDGE_20261225.
    pub(super) fn of_started(now: Instant, lifetime: RemainingLifetime) -> Self {
        let units = TimeUnits::new(lifetime.time_units().get().saturating_add(1));
        Self::Waits(now.saturating_add(units.span()))
    }

    /// Of a chain that is found on the air at `now`.
    pub(super) fn found_on_air(self, now: Instant) -> Self {
        match self {
            Self::Waits(_) | Self::GateCloses => Self::OnAir(now.saturating_add(LONGEST_EXCHANGE)),
            // It began no later than it was found first.
            Self::OnAir(until) => Self::OnAir(until),
        }
    }

    /// The instant; none of a chain that is taken back at once.
    pub(super) const fn at(self) -> Option<Instant> {
        match self {
            Self::Waits(until) | Self::OnAir(until) => Some(until),
            Self::GateCloses => None,
        }
    }

    /// Whether it came at `now`.
    pub(super) fn came(self, now: Instant) -> bool {
        self.at().is_none_or(|until| until <= now)
    }
}

/// The time within which a chain that is on the air has its end. The hardware must not be later, so
/// one that is stops the radio.
///
/// SOURCE: the longest exchange that the device starts is shorter, which [`fits`] checks as an image
/// of a buffer's size is built: IEEE Std 802.11-2024, 10.3.2.9 (an RTS, its CTS, the PPDU and its
/// answer, a SIFS between each two), the PPDU at 1 Mb/s, or the longest of an HT or HE rate.
/// SOURCE(esp32s31): HW_WIFIMAC_TX_LONGEST_EXCHANGE_20261226: 14.4 ms at the longest, 1 500 octets at
/// 1 Mb/s behind an RTS.
pub(super) const LONGEST_EXCHANGE: Duration = Duration::from_millis(25);

/// The 2.4 GHz SIFS (IEEE Std 802.11-2024, Table 19-25).
const SIFS: Duration = Duration::from_micros(10);
/// An RTS, a CTS, which is an ACK's length, and a compressed BlockAck, their FCS included (IEEE Std
/// 802.11-2024, 9.3.1.2, 9.3.1.3 and 9.3.1.8.2).
const RTS: PsduOctets = PsduOctets::new(20);
const CTS: PsduOctets = PsduOctets::new(14);
const BLOCK_ACK: PsduOctets = PsduOctets::new(32);

/// `octets` at 1 Mb/s, the slowest rate there is.
const fn at_the_slowest(octets: PsduOctets) -> Duration {
    match PhyRate::Legacy(LegacyRate::Dsss1M).max_ppdu_duration(octets) {
        Some(air) => air,
        None => Duration::from_micros(u64::MAX),
    }
}

/// The longest exchange of a device whose buffers hold an MPDU of `mpdu` octets, each control frame
/// at the slowest rate too.
const fn longest_exchange(mpdu: usize) -> Duration {
    let single = at_the_slowest(PsduOctets::new(mpdu.saturating_add(TX_TAIL_BYTES) as u32));
    let ppdu = if single.as_micros() > HE_SU_MAX_TXTIME.as_micros() {
        single
    } else {
        HE_SU_MAX_TXTIME
    };
    ppdu.saturating_add(at_the_slowest(RTS))
        .saturating_add(at_the_slowest(CTS))
        .saturating_add(at_the_slowest(BLOCK_ACK))
        .saturating_add(SIFS)
        .saturating_add(SIFS)
        .saturating_add(SIFS)
}

/// The check that the exchange of a buffer's longest MPDU ends within [`LONGEST_EXCHANGE`].
pub(super) const fn fits(mpdu: usize) {
    if longest_exchange(mpdu).as_micros() >= LONGEST_EXCHANGE.as_micros() {
        panic!("a chain on the air has its end within the bound");
    }
}

/// The time of the device: the counter that the abort's settle is held on, and the clock of its
/// chains' bounds.
pub struct TxTime<'t, K: ?Sized, T> {
    pub counter: &'t K,
    pub clock: &'t T,
}

impl<K: SettleCounter + ?Sized, T> SettleCounter for TxTime<'_, K, T> {
    type Counter = K::Counter;
    fn begin(&self, ask: Ask) -> Ticks<Self::Counter> {
        self.counter.begin(ask)
    }
    fn cycles(&self, limit: SettleLimit) -> Ticks<Self::Counter> {
        self.counter.cycles(limit)
    }
    fn sample(&self) -> Reading<Self::Counter> {
        self.counter.sample()
    }
}

impl<K: ?Sized, T: Clock> Clock for TxTime<'_, K, T> {
    fn now(&self) -> Instant {
        self.clock.now()
    }
}
