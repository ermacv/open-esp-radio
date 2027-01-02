#![no_std]
#![forbid(unsafe_code)]

//! The radio's session: one task of the application's level that owns the
//! radio's clocks, the PHY, the sensor's use and Wi-Fi's power and clocks, and
//! answers what the port asks ([`link`](oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link)).
//!
//! Three scopes, one inside the other, each a guard whose end takes its level
//! down on every way out:
//!
//! 1. **Nothing registered**, until the port asks for its MAC.
//! 2. **The PHY registered**, the sensor powered around it. Between two runs RF
//!    is closed after the policy's idle time and the registration stays; the
//!    sensor is off while RF is closed. A PHY that failed goes down here, after
//!    the MAC is home, and so does one the application asks back ([`Release`]).
//! 3. **One run under Wi-Fi's level** ([`serve`]): RF woken when it was closed,
//!    a due tracking pass, the MAC's block reset and lent; then the port's
//!    channels, the tracking's turns and the halted MAC's reset, until the MAC
//!    is home.
//!
//! The session holds no number of its own: when to track, at which shifts of
//! the temperature a branch runs and when RF closes are its [`RfPolicy`]'s. It
//! never tries again by itself: a refused start ends its question, and whoever
//! asked decides on the next.
//!
//! An image that reads the hardware between the scopes, or between a run's turns,
//! composes them itself, of [`Run`] and the PHY's own registration, in
//! [`session`]'s order.

#[cfg(test)]
extern crate std;

use core::future::{Future, poll_fn};
use core::task::Poll;
use oer_ip_espressif_tsens_driver::{Powered, Settled, TemperatureSensor};
use oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth;
use oer_portable_memory_hand_over::exchange::Reply;
use oer_portable_memory_hand_over::{AtomicWaker, QueueNotify};
use oer_portable_memory_placement::pinned;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_time_values::Instant;
use oer_protocols_radio_regulatory::QuarterDbm;
use oer_soc_espressif_esp32s31_drivers_radio_clocks::{RadioClocks, WifiBusHeld};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{
    LendsRadio, MacAtRest, UnresetMac, WifiOff, WifiOn,
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::{
    Answers, Home, Lent, NeedsMac, NoRadio, RfFailed, RfGone, RfTo, RunLink, SessionLink,
    TuneFailed, Tuned,
};
use oer_soc_espressif_esp32s31_drivers_radio_phy::owner::{Tracking, tracking_due};
use oer_soc_espressif_esp32s31_drivers_radio_phy::record::ExhaustedWait;
use oer_soc_espressif_esp32s31_drivers_radio_phy::tracking::PhyParamTrackingOutcome;
use oer_soc_espressif_esp32s31_drivers_radio_phy::wait::{WaitTally, short_settle};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    Phy, PhyObserver, PhyPlace, REGISTRATION_CHANNEL, Rf, fault::PhyFault, register,
};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    SAR_I2C_RESET_SETTLE, SensorSupply,
};

mod channel;
pub mod parts;
pub mod places;
mod policy;
mod powers;

use places::RadioPlaces;

pub use channel::phy_channel;
pub use policy::{OnBusy, RfPolicy, Thresholds};
pub use powers::PhyTargets;

#[cfg(test)]
mod tests;

/// The application's question for the radio back: the PHY taken down. It is
/// looked at between runs, so the application stops the port's run first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Release;

/// What Wi-Fi's level stands on: the registered PHY's guard, by which it comes to the radio's clocks while the
/// PHY holds its own, and which has the PHY's words in the MAC's block. The session alone knows both.
pub struct OnPhy<'g, 'p, 'a, T, P: RadioPlaces>(pub &'g mut Phy<'p, 'a, T, P>)
where
    T: Timer + SettleCounter + WaitTally;

impl<T, P> LendsRadio for OnPhy<'_, '_, '_, T, P>
where
    T: Timer + SettleCounter + WaitTally,
    P: RadioPlaces,
{
    type Placement = P;

    fn clocks(&mut self) -> &mut RadioClocks<P> {
        self.0.clocks()
    }

    fn write_back(&mut self, width: PhyChannelWidth, wifi: &WifiBusHeld) {
        self.0.write_back_in_the_mac(width, wifi);
    }
}

/// What a run is served with: the powered sensor, the timer, the application's
/// policy and what the PHY's operations are observed by.
pub struct With<'w, 's, T, P: RadioPlaces, O> {
    /// The sensor, powered: RF is open, or opened by the run.
    pub sensor: &'w mut Powered<'s, SensorSupply<P>>,
    /// The application level's timer.
    pub timer: &'w T,
    /// When to track, and at which shifts.
    pub policy: &'w RfPolicy,
    /// The PHY's observer.
    pub observer: O,
}

/// The first thing that comes in a run: a question of the port's, or a pass.
enum Next<H, R, C, F> {
    Home(H),
    Halted(R),
    Channel(C),
    Rf(F),
    Pass,
}

/// What one turn of a run did ([`Run::turn`]).
#[must_use = "the MAC that came home is the body's to give back"]
pub enum Turned<P: RadioPlaces> {
    /// A channel was tuned, or was not.
    Channel(Tuned),
    /// RF was closed or woken, or was not.
    Rf(RfGone),
    /// A tracking pass ran, and each child's outcome; or it failed, and the
    /// port was told that a stop is needed.
    Tracked(Result<PhyParamTrackingOutcome, PhyFault>),
    /// The halted MAC's block was reset.
    Halted,
    /// The MAC is home: the run is over.
    Home(MacAtRest<P>, After),
}

/// What becomes of the PHY's registration after a run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "a registration that is to end is taken down by its owner"]
pub enum After {
    /// It stays, for the next run.
    Stays,
    /// It goes down: the PHY failed in the run, or the run's start failed at the MAC.
    Ends,
}

/// The port's question for its MAC, to be answered by the run it begins.
pub type Asked<'e, N, P> = Reply<'e, 'static, NeedsMac, Lent<P>, AtomicWaker, N>;

/// One run under Wi-Fi's level, from the MAC's lending to its home. What lies in
/// the PHY, when its next pass is due among it, is asked of the PHY.
#[derive(Debug)]
#[must_use = "a run is turned until the MAC is home"]
pub struct Run {
    /// How far it came; or the PHY's failure: it is asked for nothing more, and
    /// goes down once the MAC is home.
    phase: Result<Phase, PhyFault>,
}

/// What failed in a tracking pass under a MAC that runs, for which the port is asked for its stop
/// ([`NeedStop`](oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::NeedStop)).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PassFailed {
    /// The last wait of the pass that ran out. `None`: none did, for RF was not open.
    pub wait: Option<ExhaustedWait>,
}

/// How far a run came.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    /// The port has the MAC, and the PHY serves it.
    Lent,
    /// The same, RF closed under the quiet MAC.
    Asleep,
    /// RF is open again, and the port asks its channel next. A pass that fell due meanwhile waits for that: it takes some
    /// 20 ms, and the MAC is quiet till the channel's answer.
    Woken,
    /// The MAC is halted: nothing of the run needs a tracked RF.
    Halted,
}

impl Run {
    /// Begin a run: RF woken when it was closed, the tracking pass that is due,
    /// the MAC's block reset and the MAC lent as `asked`'s answer.
    ///
    /// # Errors
    ///
    /// The MAC back at rest: the question was refused, with what failed.
    pub async fn begin<T, P, N, O>(
        on: &mut WifiOn<'_, OnPhy<'_, '_, '_, T, P>>,
        mac: UnresetMac<P>,
        asked: Asked<'_, N, P>,
        with: &mut With<'_, '_, T, P, O>,
    ) -> Result<Self, MacAtRest<P>>
    where
        T: Timer + SettleCounter + WaitTally,
        P: RadioPlaces,
        N: QueueNotify,
        O: PhyObserver + Copy,
    {
        if let Err(failed) = ready(on.over_and_bus(), with).await {
            asked.give(Err(failed));
            return Err(mac.into());
        }
        let tuned = width(on.over().0);
        asked.give(Ok(on.first_reset(mac, tuned)));
        Ok(Self {
            phase: Ok(Phase::Lent),
        })
    }

    /// The next of the port's questions answered, or the next pass run.
    ///
    /// Home is listened for through the whole run: a MAC that the port asked for nothing, a
    /// stop having come first, comes home with no reset.
    ///
    /// The one wait is for what comes next: a turn let go before it came took
    /// nothing, and from there the turn runs to its end. So its caller may wait
    /// for something of its own beside it.
    pub async fn turn<T, P, N, O>(
        &mut self,
        on: &mut WifiOn<'_, OnPhy<'_, '_, '_, T, P>>,
        link: &mut RunLink<N, PassFailed, P>,
        with: &mut With<'_, '_, T, P, O>,
    ) -> Turned<P>
    where
        T: Timer + SettleCounter + WaitTally,
        P: RadioPlaces,
        N: QueueNotify,
        O: PhyObserver + Copy,
    {
        let pass = match self.phase {
            Ok(Phase::Lent) => Some(next_pass(on.over().0, with)),
            Ok(Phase::Asleep | Phase::Woken | Phase::Halted) | Err(PhyFault) => None,
        };
        // Before anything is taken, so that a turn let go here has taken
        // nothing: what is left of the sensor's wait behind its power-on or a
        // range that the last operation wrote.
        let settled = with.sensor.settled(with.timer).await;
        let came = {
            pinned!(mut home = link.home.next());
            pinned!(mut halted = link.reset.next());
            pinned!(mut channel = link.channel.next());
            pinned!(mut rf = link.rf.next());
            pinned!(mut due = async {
                match pass {
                    Some(at) => with.timer.wait_until(at).await,
                    None => core::future::pending().await,
                }
            });
            // The first `Ready` ends the wait, and all five end with this block: none is polled
            // after its end.
            poll_fn(|cx| {
                if let Poll::Ready(home) = home.as_mut().poll(cx) {
                    return Poll::Ready(Next::Home(home));
                }
                if let Poll::Ready(halted) = halted.as_mut().poll(cx) {
                    return Poll::Ready(Next::Halted(halted));
                }
                if let Poll::Ready(channel) = channel.as_mut().poll(cx) {
                    return Poll::Ready(Next::Channel(channel));
                }
                if let Poll::Ready(rf) = rf.as_mut().poll(cx) {
                    return Poll::Ready(Next::Rf(rf));
                }
                due.as_mut().poll(cx).map(|()| Next::Pass)
            })
            .await
        };
        match came {
            Next::Home(reply) => {
                let (_, home) = reply.answer(|home| ((), home));
                let (mac, after) = match (home, self.phase) {
                    (Home::Ended(mac), Ok(_)) => (mac, After::Stays),
                    (Home::Ended(mac), Err(PhyFault)) | (Home::NotReady(mac), _) => {
                        (mac, After::Ends)
                    }
                };
                Turned::Home(mac, after)
            }
            Next::Halted(reply) => {
                if let Ok(Phase::Lent | Phase::Asleep | Phase::Woken) = self.phase {
                    self.phase = Ok(Phase::Halted);
                }
                let width = width(on.over().0);
                reply.answer(|halted| (on.reset_halted(halted, width), ()));
                Turned::Halted
            }
            Next::Channel(reply) => {
                let channel = reply.question();
                let tuned = match self.phase {
                    Ok(Phase::Lent | Phase::Asleep | Phase::Woken | Phase::Halted) => tune(
                        on.over_and_bus(),
                        phy_channel(channel),
                        settled,
                        with.observer,
                    )
                    .map_err(|PhyFault| TuneFailed),
                    // RF may be open still (a temperature that was not read
                    // leaves it so): nothing more is asked of a PHY that failed.
                    Err(PhyFault) => Err(TuneFailed),
                };
                if tuned.is_err() {
                    // The port ends the run on this answer.
                    self.phase = Err(PhyFault);
                } else if let Ok(Phase::Woken) = self.phase {
                    self.phase = Ok(Phase::Lent);
                } else {
                    // The phase stands.
                }
                reply.give(tuned);
                Turned::Channel(tuned)
            }
            Next::Rf(reply) => {
                let to = reply.question();
                let gone = match (self.phase, to) {
                    (Ok(Phase::Lent), RfTo::Close) => close(on.over().0, settled),
                    (Ok(Phase::Asleep), RfTo::Wake) => wake(on.over().0),
                    // Nothing more is asked of a PHY that failed, and the port asks no other order.
                    _ => Err(PhyFault),
                };
                self.phase = gone.map(|()| match to {
                    RfTo::Close => Phase::Asleep,
                    RfTo::Wake => Phase::Woken,
                });
                let gone = gone.map_err(|PhyFault| RfFailed);
                reply.give(gone);
                Turned::Rf(gone)
            }
            Next::Pass => {
                // Let go in the middle, a pass is due still.
                drop(settled);
                let waits = on.over().0.state().record().count();
                match track(on.over_and_bus(), with).await {
                    Ok(outcome) => Turned::Tracked(Ok(outcome)),
                    Err(PhyFault) => {
                        self.phase = Err(PhyFault);
                        let record = on.over().0.state().record();
                        // Its count rose in this pass, or what it names is an earlier one's.
                        let wait = record.last().filter(|_| record.count() != waits);
                        link.stop.raise(PassFailed { wait });
                        Turned::Tracked(Err(PhyFault))
                    }
                }
            }
        }
    }
}

/// One run whole, the body of [`WifiOff::on`]: its beginning, then its turns
/// until the MAC is home.
pub async fn serve<T, P, N, O>(
    on: &mut WifiOn<'_, OnPhy<'_, '_, '_, T, P>>,
    mac: UnresetMac<P>,
    asked: Asked<'_, N, P>,
    link: &mut RunLink<N, PassFailed, P>,
    with: &mut With<'_, '_, T, P, O>,
) -> (MacAtRest<P>, After)
where
    T: Timer + SettleCounter + WaitTally,
    P: RadioPlaces,
    N: QueueNotify,
    O: PhyObserver + Copy,
{
    let begun = {
        pinned!(begun = Run::begin(on, mac, asked, with));
        begun.await
    };
    let mut run = match begun {
        Ok(run) => run,
        Err(mac) => return (mac, After::Ends),
    };
    loop {
        if let Turned::Home(mac, after) = run.turn(on, link, with).await {
            return (mac, after);
        }
    }
}

/// RF open for a run, Wi-Fi's bus with it, and a due pass run, as the vendor asks for one at every
/// enable.
async fn ready<T, P, O>(
    (OnPhy(phy), wifi): (&mut OnPhy<'_, '_, '_, T, P>, &WifiBusHeld),
    with: &mut With<'_, '_, T, P, O>,
) -> Result<(), NoRadio>
where
    T: Timer + SettleCounter + WaitTally,
    P: RadioPlaces,
    O: PhyObserver + Copy,
{
    match phy.rf() {
        Rf::Open(_) => {}
        Rf::Closed(closed) => {
            let Ok(_open) = closed.wake() else {
                return Err(NoRadio::Wake);
            };
        }
        Rf::Out => return Err(NoRadio::Registration),
    }
    match tracking_due(phy.state(), with.timer.now(), with.policy.tracking_period) {
        Tracking::Due => track((&mut OnPhy(phy), wifi), with)
            .await
            .map(|_outcome| ())
            .map_err(|PhyFault| NoRadio::Tracking),
        Tracking::NotBefore(_) => Ok(()),
    }
}

/// When the run's next pass is.
fn next_pass<T, P, O>(phy: &Phy<'_, '_, T, P>, with: &With<'_, '_, T, P, O>) -> Instant
where
    T: Timer + SettleCounter + WaitTally,
    P: RadioPlaces,
{
    let now = with.timer.now();
    match tracking_due(phy.state(), now, with.policy.tracking_period) {
        Tracking::Due => now,
        Tracking::NotBefore(at) => at,
    }
}

/// One tracking pass: the temperature measured, the policy's decision on it, the
/// pass that executes it, each a plain function that holds its caller's level for
/// its length. It waits before each for what is left of the sensor's time: the
/// pass reads the temperature again where it restores the channel, and the first
/// reading may have written the range.
async fn track<T, P, O>(
    (OnPhy(phy), wifi): (&mut OnPhy<'_, '_, '_, T, P>, &WifiBusHeld),
    with: &mut With<'_, '_, T, P, O>,
) -> Result<PhyParamTrackingOutcome, PhyFault>
where
    T: Timer + SettleCounter + WaitTally,
    P: RadioPlaces,
    O: PhyObserver + Copy,
{
    let mut observer = with.observer;
    let Rf::Open(mut open) = phy.rf() else {
        return Err(PhyFault);
    };
    let measured =
        open.measure_temperature(with.sensor.settled(with.timer).await, &mut observer)?;
    let inputs = open.state().tracking_inputs(&measured, with.timer.now());
    let decided = measured.decide(with.policy.decide(&inputs));
    let (_open, outcome) = open.track(
        with.sensor.settled(with.timer).await,
        observer,
        decided,
        wifi,
    )?;
    Ok(outcome)
}

/// RF closed under the quiet MAC. The sensor stays powered, and its next reading needs no wait.
fn close<T, P>(
    phy: &mut Phy<'_, '_, T, P>,
    sensor: Settled<'_, '_, SensorSupply<P>, T>,
) -> Result<(), PhyFault>
where
    T: Timer + SettleCounter + WaitTally,
    P: RadioPlaces,
{
    let Rf::Open(open) = phy.rf() else {
        return Err(PhyFault);
    };
    let _closed = open.close(sensor)?;
    Ok(())
}

/// RF open again, on the channel that it was closed on.
fn wake<T, P>(phy: &mut Phy<'_, '_, T, P>) -> Result<(), PhyFault>
where
    T: Timer + SettleCounter + WaitTally,
    P: RadioPlaces,
{
    let Rf::Closed(closed) = phy.rf() else {
        return Err(PhyFault);
    };
    let _open = closed.wake()?;
    Ok(())
}

/// The channel tuned, and the PHY's cap on the powers there. The MAC is quiet, or its core not
/// open.
fn tune<T, P, O>(
    (OnPhy(phy), wifi): (&mut OnPhy<'_, '_, '_, T, P>, &WifiBusHeld),
    channel: oer_soc_espressif_esp32s31_drivers_radio_phy::ChannelRequest,
    sensor: Settled<'_, '_, SensorSupply<P>, T>,
    mut observer: O,
) -> Result<Option<QuarterDbm>, PhyFault>
where
    T: Timer + SettleCounter + WaitTally,
    P: RadioPlaces,
    O: PhyObserver + Copy,
{
    let Rf::Open(open) = phy.rf() else {
        return Err(PhyFault);
    };
    let open = open.select_channel(sensor, channel, wifi, &mut observer)?;
    Ok(open.channel_power_cap())
}

/// The width the MAC's block is written back for: the tuned channel's. A PHY
/// that offers nothing goes down after the run, and the next registration
/// tunes its own channel, whose width it is then.
fn width<T, P>(phy: &mut Phy<'_, '_, T, P>) -> PhyChannelWidth
where
    T: Timer + SettleCounter + WaitTally,
    P: RadioPlaces,
{
    match phy.rf() {
        Rf::Open(open) => open.channel().width,
        Rf::Closed(closed) => closed.channel().width,
        Rf::Out => REGISTRATION_CHANNEL.width,
    }
}

/// What comes first: `first`, when both are there.
async fn either<A, B>(
    first: impl Future<Output = A>,
    other: impl Future<Output = B>,
) -> Came<A, B> {
    pinned!(mut first = first);
    pinned!(mut other = other);
    // The first `Ready` ends the wait: neither is polled after its end.
    poll_fn(|cx| match first.as_mut().poll(cx) {
        Poll::Ready(first) => Poll::Ready(Came::First(first)),
        Poll::Pending => other.as_mut().poll(cx).map(Came::Other),
    })
    .await
}

/// Which of two came.
enum Came<A, B> {
    First(A),
    Other(B),
}

/// What the session owns for its life, each in its owner's frame, everything off.
pub struct Radio<'r, 'a, T, P: RadioPlaces>
where
    T: Timer + SettleCounter + WaitTally,
{
    /// The PHY's place, which borrows the radio's clocks.
    pub place: &'r mut PhyPlace<'a, T, P>,
    /// The temperature sensor, off.
    pub sensor: TemperatureSensor<'r, SensorSupply<P>>,
    /// The application level's timer.
    pub timer: &'r T,
}

/// The radio's whole life. Its future lies in the place of its task, which awaits
/// it for good. Let go all the same, it takes the PHY down and gives the port the question back that it
/// had in work; what it owned is gone with it, `wifi` too. Whoever wants the radio back asks for it by
/// [`Release`], which is answered with everything down and the MAC at home.
pub async fn session<T, P, N, R, O>(
    radio: Radio<'_, '_, T, P>,
    wifi: WifiOff<P>,
    link: &mut SessionLink<N, PassFailed, P>,
    release: &mut Answers<Release, (), R>,
    policy: &RfPolicy,
    observer: O,
) -> !
where
    T: Timer + SettleCounter + WaitTally,
    P: RadioPlaces,
    N: QueueNotify,
    R: QueueNotify,
    O: PhyObserver + Copy,
{
    let Radio {
        place,
        mut sensor,
        timer,
    } = radio;
    let settle = || short_settle(timer, SAR_I2C_RESET_SETTLE);
    let mut wifi = wifi;
    loop {
        // Nothing is registered.
        let mut asked = match either(link.mac.next(), release.next()).await {
            Came::First(asked) => asked,
            Came::Other(reply) => {
                reply.give(());
                continue;
            }
        };
        // Made before the PHY's guard, so that it is switched off after it on
        // every way out.
        let mut powered = sensor.power_on(settle, timer);
        let settled = powered.settled(timer).await;
        let registered = {
            pinned!(registered = register(&mut *place, settled, observer));
            registered.await
        };
        let mut phy = match registered {
            Ok(phy) => phy,
            Err(PhyFault) => {
                asked.give(Err(NoRadio::Registration));
                continue;
            }
        };
        let released = loop {
            let mut with = With {
                sensor: &mut powered,
                timer,
                policy,
                observer,
            };
            let (off, after) = {
                let mut over = OnPhy(&mut phy);
                pinned!(
                    up = wifi.on(&mut over, async |on, mac| {
                        pinned!(served = serve(on, mac, asked, &mut link.run, &mut with));
                        served.await
                    })
                );
                up.await
            };
            wifi = off;
            match after {
                After::Stays => {}
                After::Ends => break None,
            }
            // Nobody needs RF. It stays open for the policy's time.
            let idle = async {
                match timer.deadline_after(policy.rf_idle) {
                    Ok(at) => timer.wait_until(at).await,
                    // Never, by the clock's range.
                    Err(_) => core::future::pending().await,
                }
            };
            asked = match either(either(link.mac.next(), release.next()), idle).await {
                Came::First(Came::First(asked)) => asked,
                Came::First(Came::Other(reply)) => break Some(reply),
                Came::Other(()) => {
                    if let Rf::Open(open) = phy.rf()
                        && open.close(powered.settled(timer).await).is_err()
                    {
                        break None;
                    }
                    // The sensor is off as long as RF is closed.
                    drop(powered);
                    let came = either(link.mac.next(), release.next()).await;
                    powered = sensor.power_on(settle, timer);
                    match came {
                        Came::First(asked) => asked,
                        Came::Other(reply) => break Some(reply),
                    }
                }
            };
        };
        drop(phy);
        drop(powered);
        if let Some(reply) = released {
            reply.give(());
        }
    }
}
