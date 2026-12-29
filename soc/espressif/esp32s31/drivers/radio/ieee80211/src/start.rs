//! The MAC's cold preparation with its wait: the HAL's three parts ([`ResetMac::begin_cold_start`],
//! [`StartingMac::look`](oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::StartingMac::look),
//! [`ReadyMac::configure`](oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::ReadyMac::configure)),
//! and between the first two the time that its caller gives the ready edge ([`Preparing`]). The port
//! looks as its polls come; [`prepare`] waits for each look by a timer.

use oer_ip_espressif_wifi_mac_block::RxUnitsPerInterrupt;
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
    pub fn begin(
        mac: ResetMac<M>,
        walker: &mut WifiRxDmaRegisters<M>,
        now: Instant,
        within: Duration,
    ) -> Self {
        Self {
            mac: mac.begin_cold_start(walker),
            look: now,
            until: now.saturating_add(within),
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
                let look = now.saturating_add(BETWEEN_LOOKS).min(until);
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
/// The ready edge was not there at the deadline: the MAC is given up, and its way home is its block's reset.
pub async fn prepare<M: RadioPlaces, S: MacDelayEntropy, T: Timer>(
    mac: ResetMac<M>,
    walker: &mut WifiRxDmaRegisters<M>,
    platform: &mut S,
    (config, units): (MacColdStartConfig, RxUnitsPerInterrupt),
    (timer, deadline): (&T, Duration),
) -> Result<PreparedMac<M>, HaltedMac<M>> {
    let mut preparing = Preparing::begin(mac, walker, timer.now(), deadline);
    loop {
        preparing = match preparing.look(timer.now()) {
            Looked::Ready(ready) => {
                return Ok(ready.configure(walker, platform, config, units));
            }
            Looked::Later(preparing) => preparing,
            Looked::Never(mac) => return Err(mac),
        };
        timer.wait_until(preparing.next()).await;
    }
}

#[cfg(test)]
mod tests;
