//! What a radio has whatever its role is: what the start has of the chip for it, its session on the application's level,
//! and who asks the curve's engine.

use core::mem::MaybeUninit;
use core::num::NonZeroU16;

use oer_ip_espressif_tsens_driver::TemperatureSensor;
use oer_portable_crypto_contracts_engine::curve::{Completion, Engine as CurveEngine, Question};
use oer_portable_memory_hand_over::exchange::Answering;
use oer_portable_memory_placement::pinned;
use oer_portable_time_contracts_clock::Timer;
use oer_protocols_ieee80211_contracts_lower_mac::InstanceChannel;
use oer_protocols_ieee80211_core_arbiter::CheckedArbiterPolicy;
use oer_protocols_ieee80211_core_controller::failing::RadioPolicy;
use oer_protocols_ieee80211_core_security_rsn::RoundsATurn;
use oer_protocols_ieee80211_core_security_rsn::sae::token::TokenAsker;
use oer_protocols_ieee80211_runtime::curve;
use oer_soc_espressif_esp32s31_composition::start::SystemClock;
use oer_soc_espressif_esp32s31_drivers_radio_clocks::Reference;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacSeen;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::SessionLink;
use oer_soc_espressif_esp32s31_drivers_radio_phy::wait::PhyTimer;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{NoopPhyObserver, PhyPlace};
use oer_soc_espressif_esp32s31_drivers_radio_session::{self as session, PassFailed, Release};
pub use oer_soc_espressif_esp32s31_drivers_radio_session::{OnBusy, RfPolicy, Thresholds};
pub use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::TemperatureShift;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_esp32s31_hal::system::radio_parts::RadioParts;

use crate::memory::Table;
use crate::parts::{Identity, SessionParts};

/// How much of a pre-shared key a turn of the controller's task takes: 82 us of the hash engine from its
/// 240 MHz reference, and the whole key 45 ms of turns (`HW726_S31_PASSWORD_KEY_20261228`).
pub(crate) const ROUNDS_A_TURN: RoundsATurn =
    RoundsATurn::new(const { NonZeroU16::new(16).unwrap() });

/// What the start has of the chip for the radio.
pub struct Found {
    pub radio: RadioParts,
    /// The radio's share of the clock tree.
    pub reference: Reference,
    /// What the MAC's handler latches.
    pub seen: MacSeen,
    pub identity: Identity,
    pub cycles: CycleCounter,
    pub clock: SystemClock,
}

/// The ends of the curve engine's owner of an access point's or a station's asker `A`: a handshake, for which the other side
/// waits, before a token.
pub type CurveAnswers<A> = (CurveAnswer<A>, (CurveAnswer<TokenAsker>, ()));
pub(crate) type CurveAnswer<A> = Answering<'static, Question<A>, Completion<A>>;

/// The session's side, everything off.
pub struct Session<T: Table> {
    pub(crate) parts: SessionParts,
    pub(crate) link: SessionLink<T::Notify, PassFailed>,
    pub(crate) release: Answering<'static, Release, ()>,
    pub(crate) policy: session::RfPolicy,
    pub(crate) cycles: CycleCounter,
}

impl<T: Table> Session<T> {
    /// The radio's session, which its task awaits for good: the PHY, the sensor's use and Wi-Fi's power and
    /// clocks, everything off until the port asks for its MAC.
    ///
    /// Its future is neither let go nor leaked. Dropped, it takes Wi-Fi's clocks and power from under a port that may
    /// have its MAC yet. Leaked (`core::mem::forget`), it leaves the PHY and Wi-Fi as they stand until the
    /// chip's reset, and nobody answers the port. The way down is the application's: it asks for the radio's stop.
    pub fn run(self, timer: &impl Timer) -> impl Future<Output = ()> {
        let Self {
            mut parts,
            mut link,
            mut release,
            policy,
            cycles,
        } = self;
        async move {
            let timer = PhyTimer::new(timer, cycles);
            let mut phy = MaybeUninit::uninit();
            let phy = PhyPlace::place(&mut phy, &mut parts.clocks, &mut parts.phy, &timer);
            pinned!(
                session = session::session(
                    session::Radio {
                        place: phy,
                        sensor: TemperatureSensor::take(
                            &mut parts.sensor,
                            &mut parts.sensor_supply
                        ),
                        timer: &timer,
                    },
                    parts.wifi,
                    &mut link,
                    &mut release,
                    &policy,
                    NoopPhyObserver,
                )
            );
            session.await
        }
    }
}

/// Serve the questions for the curve's engine for good.
pub async fn curve(engine: &mut impl CurveEngine, mut answers: impl curve::Askers) {
    curve::serve(engine, &mut answers).await
}

/// The application's numbers: the radio's own, said once whatever its roles are, and those of its role, or of each of them.
pub struct Settings<C: InstanceChannel, R> {
    /// When the PHY is tracked and what a pass does, and how long RF stays open for nobody.
    pub rf: RfPolicy,
    pub failing: &'static RadioPolicy,
    /// How visits of other channels lie beside the link, and between two beacons of ours.
    pub arbiter: CheckedArbiterPolicy<C>,
    pub role: R,
}
