//! The MAC's cold preparation with its wait: the HAL's three parts ([`ResetMac::begin_cold_start`],
//! [`StartingMac::look`](oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::StartingMac::look),
//! [`ReadyMac::configure`](oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::ReadyMac::configure)),
//! and between the first two the time that its caller gives the ready edge ([`Preparing`]). The port
//! looks as its polls come; [`prepare`] waits for each look by a timer.

use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::{
    client::{HaltedMac, PreparedMac, ReadyMac, ResetMac, StartingMac},
    init::{MacColdStartConfig, MacDelayEntropy, Started},
    registers::WifiRxDmaRegisters,
};
use oer_soc_espressif_esp32s31_hal::radio::places::RadioPlaces;

/// The wait between two looks at the ready edge.
const BETWEEN_LOOKS: Duration = Duration::from_micros(10);

/// Why the MAC did not come out prepared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotReady {
    /// Its ready edge was not there at the deadline.
    NoEdge,
    /// The clock cannot hold the deadline.
    Clock,
}

/// A MAC that was asked to start, with the times of its looks at the ready edge.
pub struct Preparing<M: RadioPlaces> {
    mac: StartingMac<M>,
    /// The next look.
    look: Instant,
    /// The last one.
    until: Instant,
}

/// What a look came to.
#[must_use = "a MAC that was asked to start goes on, or home by its block's reset"]
pub enum Looked<M: RadioPlaces> {
    /// It is ready to be configured.
    Ready(ReadyMac<M>),
    /// It is looked at again at [`Preparing::next`].
    Later(Preparing<M>),
    /// Its edge did not come: given up.
    Never(HaltedMac<M>),
}

impl<M: RadioPlaces> Preparing<M> {
    /// Ask `mac` to start at `now`, its ready edge due within `within`. The first look is at once.
    ///
    /// # Errors
    ///
    /// The clock cannot hold the deadline: nothing would end the wait, so the MAC is given up.
    pub fn begin(
        mac: ResetMac<M>,
        walker: &mut WifiRxDmaRegisters<M>,
        now: Instant,
        within: Duration,
    ) -> Result<Self, HaltedMac<M>> {
        let mac = mac.begin_cold_start(walker);
        match now.checked_add(within) {
            Some(until) => Ok(Self {
                mac,
                look: now,
                until,
            }),
            None => Err(mac.give_up()),
        }
    }

    /// The instant of the next look.
    pub const fn next(&self) -> Instant {
        self.look
    }

    /// Look at the ready edge at `now`: once every 10 us, and at the deadline last.
    pub fn look(self, now: Instant) -> Looked<M> {
        let Self { mac, look, until } = self;
        if now < look {
            return Looked::Later(Self { mac, look, until });
        }
        match mac.look() {
            Started::Ready(ready) => Looked::Ready(ready),
            Started::Pending(mac) if now >= until => Looked::Never(mac.give_up()),
            Started::Pending(mac) => {
                let look = now
                    .checked_add(BETWEEN_LOOKS)
                    .map_or(until, |next| next.min(until));
                Looked::Later(Self { mac, look, until })
            }
        }
    }

    /// Given up before its edge came.
    pub fn give_up(self) -> HaltedMac<M> {
        self.mac.give_up()
    }
}

/// Prepare the MAC, waiting by `timer`: configured as `config` says once it is ready. `deadline`
/// counts from the request, and one look always comes; the vendor waits forever.
///
/// # Errors
///
/// Why it is not prepared, with the MAC given up: its way home is its block's reset.
pub async fn prepare<M: RadioPlaces, S: MacDelayEntropy, T: Timer>(
    mac: ResetMac<M>,
    walker: &mut WifiRxDmaRegisters<M>,
    platform: &mut S,
    config: MacColdStartConfig,
    (timer, deadline): (&T, Duration),
) -> Result<PreparedMac<M>, (HaltedMac<M>, NotReady)> {
    let mut preparing = match Preparing::begin(mac, walker, timer.now(), deadline) {
        Ok(preparing) => preparing,
        Err(mac) => return Err((mac, NotReady::Clock)),
    };
    loop {
        preparing = match preparing.look(timer.now()) {
            Looked::Ready(ready) => {
                return Ok(ready.configure(walker, platform, config, crate::UNITS_PER_INTERRUPT));
            }
            Looked::Later(preparing) => preparing,
            Looked::Never(mac) => return Err((mac, NotReady::NoEdge)),
        };
        timer.wait_until(preparing.next()).await;
    }
}

#[cfg(test)]
mod tests;
