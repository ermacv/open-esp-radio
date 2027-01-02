//! RF closed under a MAC that runs: the radio's session as the product's is, with one question more of the port's task,
//! to be away until an instant. The port asks it behind its retune's question, which it asks with the MAC quiet; the
//! session looks at this one first, so RF is closed and woken under that quiet MAC, and the channel is answered behind.
//!
//! SOURCE: the order is the vendor's, complete pinned `libnet80211[ieee80211_ioctl.o]::wifi_rf_phy_disable` and
//! `::wifi_rf_phy_enable`, as `libpp[pm.o]::pm_sleep` and `::pm_dream` call them: the MAC's stop asked and waited for
//! (`ic_mac_deinit`), then the PHY; the PHY, then the stop let go (`ic_mac_init`). Between the two he disables the
//! receive walker too (`libpp[wdev.o]::wdev_mac_sleep`, where nothing lies in the list), and here it stays enabled.

#![cfg_attr(
    not(feature = "naps"),
    expect(
        dead_code,
        reason = "only the station with `naps` has a session that reads these"
    )
)]

#[cfg(feature = "naps")]
use core::future::poll_fn;
use core::sync::atomic::{AtomicU32, Ordering};
#[cfg(feature = "naps")]
use core::task::Poll;

use oer_portable_memory_hand_over::{
    AtomicWaker,
    exchange::{Answering, Asking, Exchange},
};
#[cfg(feature = "naps")]
use oer_portable_time_contracts_clock::Timer;
#[cfg(feature = "naps")]
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_time_values::Instant;

use crate::image::DataNotify;

/// To be away until `until`.
#[derive(Clone, Copy)]
pub(crate) struct Doze {
    /// When the way back begins.
    pub(crate) until: Instant,
    /// RF is closed meanwhile.
    pub(crate) closes: bool,
}

/// How it went.
#[derive(Clone, Copy)]
pub(crate) struct Dozed {
    /// RF was closed, or this was the time to.
    pub(crate) closed: Instant,
    /// The way back began, and RF was open again.
    pub(crate) begins: Instant,
    pub(crate) open: Instant,
    /// The entries of the MAC's handler in between, and the events that they found.
    pub(crate) raised: u32,
    pub(crate) raised_bits: u32,
}

pub(crate) type Naps = Exchange<Doze, Option<Dozed>, AtomicWaker, DataNotify>;
/// The end of the port's task.
pub(crate) type NapAsks = Asking<'static, Doze, Option<Dozed>, AtomicWaker, DataNotify>;
/// Where that end is.
pub(crate) enum Word {
    /// No nap is out.
    Home(NapAsks),
    /// One is, or did not come back.
    Out,
}
/// The session's. `None` is answered where RF did not close or wake.
pub(crate) type Dozes = Answering<'static, Doze, Option<Dozed>, AtomicWaker, DataNotify>;

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The passes of the PHY's tracking.
    static PASSES: AtomicU32 = AtomicU32::new(0), in critical_data "port_probe_passes";
}

/// How many passes of the tracking ran.
pub(crate) fn passes() -> u32 {
    PASSES.load(Ordering::SeqCst)
}

#[cfg(feature = "naps")]
pub(crate) use with_naps::session;

#[cfg(feature = "naps")]
mod with_naps {
    use super::{Doze, Dozed, Dozes, Ordering, PASSES, Poll, Timer, poll_fn};
    use crate::image::{DataNotify, entries, seen_bits};
    use oer_portable_memory_placement::pinned;
    use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{WifiOff, WifiOn};
    use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::{NoRadio, SessionLink};
    use oer_soc_espressif_esp32s31_drivers_radio_phy::wait::{WaitTally, short_settle};
    use oer_soc_espressif_esp32s31_drivers_radio_phy::{NoopPhyObserver, Rf, register};
    use oer_soc_espressif_esp32s31_drivers_radio_session::{
        After, OnPhy, PassFailed, Radio, RfPolicy, Run, Turned, With,
    };
    use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::SAR_I2C_RESET_SETTLE;

    /// The product's `session`, with naps between the turns of a run. Nobody asks for the radio back.
    pub(crate) async fn session<T>(
        radio: Radio<'_, '_, T, oer_portable_machine_mmio::ChipPlaces>,
        wifi: WifiOff,
        link: &mut SessionLink<DataNotify, PassFailed>,
        policy: &RfPolicy,
        dozes: &mut Dozes,
    ) -> !
    where
        T: Timer + super::SettleCounter + WaitTally,
    {
        let Radio {
            place,
            mut sensor,
            timer,
        } = radio;
        let settle = || short_settle(timer, SAR_I2C_RESET_SETTLE);
        let mut wifi = wifi;
        loop {
            let mut asked = link.mac.next().await;
            let mut powered = sensor.power_on(settle, timer);
            let settled = powered.settled(timer).await;
            let registered = {
                pinned!(registered = register(&mut *place, settled, NoopPhyObserver));
                registered.await
            };
            let Ok(mut phy) = registered else {
                asked.give(Err(NoRadio::Registration));
                continue;
            };
            loop {
                let mut with = With {
                    sensor: &mut powered,
                    timer,
                    policy,
                    observer: NoopPhyObserver,
                };
                let (off, after) = {
                    let mut over = OnPhy(&mut phy);
                    pinned!(
                        up = wifi.on(&mut over, async |on, mac| {
                            let begun = {
                                pinned!(begun = Run::begin(on, mac, asked, &mut with));
                                begun.await
                            };
                            let mut run = match begun {
                                Ok(run) => run,
                                Err(mac) => return (mac, After::Ends),
                            };
                            loop {
                                let turned = {
                                    pinned!(mut arrived = dozes.arrived());
                                    pinned!(mut turn = run.turn(on, &mut link.run, &mut with));
                                    // A doze first: the channel's question lies there beside it. A turn that is let go
                                    // here waits for what comes next, and took nothing.
                                    poll_fn(|cx| {
                                        if arrived.as_mut().poll(cx).is_ready() {
                                            return Poll::Ready(None);
                                        }
                                        turn.as_mut().poll(cx).map(Some)
                                    })
                                    .await
                                };
                                match turned {
                                    None => {
                                        let Some(reply) = dozes.try_next() else {
                                            continue;
                                        };
                                        let doze = reply.question();
                                        reply.give(nap(on, doze, &mut with).await);
                                    }
                                    Some(Turned::Tracked(_)) => {
                                        PASSES.fetch_add(1, Ordering::SeqCst);
                                    }
                                    Some(Turned::Channel(_) | Turned::Rf(_) | Turned::Halted) => {}
                                    Some(Turned::Home(mac, after)) => return (mac, after),
                                }
                            }
                        })
                    );
                    up.await
                };
                wifi = off;
                match after {
                    After::Stays => {}
                    After::Ends => break,
                }
                asked = link.mac.next().await;
            }
            drop(phy);
            drop(powered);
        }
    }

    /// RF closed until `doze` ends, and woken.
    async fn nap<T>(
        on: &mut WifiOn<'_, OnPhy<'_, '_, '_, T, oer_portable_machine_mmio::ChipPlaces>>,
        doze: Doze,
        with: &mut With<'_, '_, T, oer_portable_machine_mmio::ChipPlaces, NoopPhyObserver>,
    ) -> Option<Dozed>
    where
        T: Timer + super::SettleCounter + WaitTally,
    {
        if doze.closes {
            let settled = with.sensor.settled(with.timer).await;
            let Rf::Open(open) = on.over().0.rf() else {
                return None;
            };
            let _closed = open.close(settled).ok()?;
        }
        let closed = with.timer.now();
        let before = entries();
        let _earlier = seen_bits();
        with.timer.wait_until(doze.until).await;
        let (raised, raised_bits) = (entries().wrapping_sub(before), seen_bits());
        let begins = with.timer.now();
        if doze.closes {
            let Rf::Closed(closed) = on.over().0.rf() else {
                return None;
            };
            let _open = closed.wake().ok()?;
        }
        Some(Dozed {
            closed,
            begins,
            open: with.timer.now(),
            raised,
            raised_bits,
        })
    }
}
