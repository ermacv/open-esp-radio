//! Who serves the port's receive ring: a task of a level of its own above the port's
//! ([`LevelServer`]), or the port's own task as it stages ([`TaskServer`]).
//!
//! The two are one core ([`service`]) entered from two places, over the same queues: units down,
//! long places home, and the spares where they rest. The composition names one, and the MAC handler
//! pends its task. The port asks the same of both ([`RingServer`]) and does not know which it is.
//!
//! A level of its own is for a port whose longest run is longer than the ring lasts; one task has
//! neither the second entry nor the raises between the two.

use core::convert::Infallible;
use core::mem::MaybeUninit;
use core::task::Context;

use oer_ip_espressif_wifi_mac_receive_order::Anomaly;
use oer_portable_memory_hand_over::{LatchRaise, LatchTake};
use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee80211_contracts_lower_mac::{Rest, Signal};
use oer_soc_espressif_family_contracts_platform::LevelTaskLine;
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{Ends, Stop};

use crate::{
    Indicated, Indication, KeeperEnd, KeeperOutcome, KeeperRecord, KeeperRing, KeeperStart, Order,
    Orders, Service,
};

/// Who serves a ring whose units go down a queue of `DOWN` cells, and whose `PLACES` long places
/// hold `L` octets each.
pub trait RingServer<const L: usize, const DOWN: usize, const PLACES: usize> {
    /// The ring served.
    type Ring: KeeperRing;
    /// The proof that the port runs where the server's operations may.
    type Hart;
    /// The server at rest: what its start takes beside the ring.
    type Resting;
    /// The server at work, held by the port until its stop.
    type Serving;
    /// Its stop under way, where its end is waited for; [`Infallible`] where it ends at once.
    type Stops;

    /// Serve the published `ring`, its walker enabled: the acceptance point. Refuses nothing.
    fn start(
        &mut self,
        at: Self::Resting,
        ring: Self::Ring,
        walker: <Self::Ring as KeeperRing>::Enabled,
        hart: &Self::Hart,
    ) -> Self::Serving;
    /// The MAC said that it received since the last look: whoever serves in the port's task owes a
    /// walk.
    fn came(&self, serving: &mut Self::Serving);
    /// The port asks whether a unit is down, and has a place for one: whoever serves in the port's
    /// task serves here where a walk is owed, or where the last one left the ring's end unseen.
    fn look(&self, serving: &mut Self::Serving);
    /// The port takes units down now: whoever serves in the port's task serves here, whatever is
    /// owed.
    fn serve(&self, serving: &mut Self::Serving);
    /// Spares or long places went up: whether the port makes another round for what was left in the
    /// ring for want of them, or is told of it.
    fn went_up(&self, serving: &Self::Serving, hart: &Self::Hart) -> Rest;
    /// Whether the walk saw what the hardware must not do. Raised, it stands until the stop, and
    /// nothing is served.
    fn needs_stop(&mut self, serving: &mut Self::Serving) -> Signal;
    /// End the service. What it sent down before is still down: the port brings it home.
    fn stop(
        &mut self,
        serving: Self::Serving,
        hart: &Self::Hart,
    ) -> Ending<Ended<Self::Resting, Self::Ring>, Self::Stops>;
    /// The end of the service whose stop is under way.
    ///
    /// # Errors
    ///
    /// Its stop is under way still. The port's task is woken as it ends.
    fn poll_ended(
        &mut self,
        stops: Self::Stops,
        hart: &Self::Hart,
        cx: &mut Context<'_>,
    ) -> Result<Ended<Self::Resting, Self::Ring>, Self::Stops>;
}

/// What a stop of a service came to at once.
#[must_use = "a service that stops is polled to its end"]
pub enum Ending<E, S> {
    /// It ended.
    Ended(E),
    /// Its end is waited for.
    Waits(S),
}

/// What a server's stop gives back.
pub struct Ended<A, R: KeeperRing> {
    /// The server at rest.
    pub at: A,
    /// The ring, in its place.
    pub ring: R,
    /// The walker's edge.
    pub edge: R::Edge,
    /// What was served.
    pub record: KeeperRecord,
    /// How the service ended.
    pub outcome: KeeperOutcome<R::Control>,
}

/// One service of the ring, counted: why it stopped and whether units went down.
///
/// # Errors
///
/// The walk's anomaly.
// As hot as the entries that call it: its place in SRAM does not hang on whether it is
// inlined there.
#[oer_portable_memory_hot::uncached]
pub(crate) fn service<
    R: KeeperRing,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
>(
    ring: &mut R,
    ends: &mut Ends<'static, 'static, R::Spares, L, LONGEST, DOWN, PLACES>,
    record: &mut KeeperRecord,
) -> Result<(Stop, Sent), Anomaly<R::Control>> {
    let Service { served, end } = ring.serve(ends);
    record.count(&served);
    end?;
    let sent = match (served.rebound, served.joined) {
        (0, 0) => Sent::Nothing,
        _ => Sent::Units,
    };
    Ok((served.stop, sent))
}

/// What a service sent down.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Sent {
    Nothing,
    Units,
}

/// What the keeper's start takes beside the ring, while it is at rest.
pub struct KeeperParts<
    R: KeeperRing<Spares: 'static> + 'static,
    P: 'static,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
> {
    /// Where the spares rest, and the keeper's ends of the two queues.
    pub ends: Ends<'static, 'static, R::Spares, L, LONGEST, DOWN, PLACES>,
    /// What the port orders.
    pub orders: LatchTake<Orders>,
    /// The keeper's indication.
    pub indication: LatchRaise<Indication>,
    /// The pend of the port's task, which the keeper's future makes its
    /// raise of from its own level.
    pub pend: P,
    /// Where its start and its end lie as they cross the level.
    pub places: KeeperPlaces<R, P, L, LONGEST, DOWN, PLACES>,
}

/// The places of what the keeper is started with and of what its end gives back, both empty
/// while it is at rest.
pub struct KeeperPlaces<
    R: KeeperRing<Spares: 'static> + 'static,
    P: 'static,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
> {
    /// The start's.
    pub start: &'static mut MaybeUninit<KeeperStart<R, P, L, LONGEST, DOWN, PLACES>>,
    /// The end's.
    pub end: &'static mut MaybeUninit<KeeperEnd<R, P, L, LONGEST, DOWN, PLACES>>,
}

/// The keeper at rest: the proof of its rest and what its start takes beside
/// the ring.
pub struct AtRest<
    K: LevelTaskLine,
    R: KeeperRing<Spares: 'static> + 'static,
    P: 'static,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
> {
    resting: K::Resting,
    keeper: KeeperParts<R, P, L, LONGEST, DOWN, PLACES>,
}

impl<
    K: LevelTaskLine,
    R: KeeperRing<Spares: 'static> + 'static,
    P: 'static,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
> AtRest<K, R, P, L, LONGEST, DOWN, PLACES>
{
    /// The keeper at rest, as the composition's claim makes it once.
    pub fn new(resting: K::Resting, keeper: KeeperParts<R, P, L, LONGEST, DOWN, PLACES>) -> Self {
        Self { resting, keeper }
    }
}

/// The ring served by the keeper ([`keep`](crate::keep)), a task of a level above the port's.
pub struct LevelServer<K: LevelTaskLine> {
    line: K,
    orders: LatchRaise<Orders>,
    indication: LatchTake<Indication>,
}

impl<K: LevelTaskLine> LevelServer<K> {
    /// The server over its keeper's line, the orders to it and its indication.
    pub const fn new(
        line: K,
        orders: LatchRaise<Orders>,
        indication: LatchTake<Indication>,
    ) -> Self {
        Self {
            line,
            orders,
            indication,
        }
    }
}

/// The keeper's stop, ordered and not ended, with the proof `U` that the keeper runs.
pub struct KeeperStops<U>(U);

/// The keeper at work: the proof `U` that it runs, and what it indicated since its start.
pub struct KeeperServes<U> {
    running: U,
    indicated: Indication,
}

impl<K, R, P, const L: usize, const LONGEST: usize, const DOWN: usize, const PLACES: usize>
    RingServer<L, DOWN, PLACES> for LevelServer<K>
where
    R: KeeperRing<Spares: 'static> + 'static,
    P: 'static,
    K: LevelTaskLine<
            Start = Occupied<'static, KeeperStart<R, P, L, LONGEST, DOWN, PLACES>>,
            Output = Occupied<'static, KeeperEnd<R, P, L, LONGEST, DOWN, PLACES>>,
        >,
{
    type Ring = R;
    type Hart = K::Hart;
    type Resting = AtRest<K, R, P, L, LONGEST, DOWN, PLACES>;
    type Serving = KeeperServes<K::Running>;
    type Stops = KeeperStops<K::Running>;

    fn start(
        &mut self,
        at: Self::Resting,
        ring: R,
        walker: R::Enabled,
        hart: &K::Hart,
    ) -> KeeperServes<K::Running> {
        let AtRest {
            resting,
            keeper:
                KeeperParts {
                    ends,
                    orders,
                    indication,
                    pend,
                    places: KeeperPlaces { start, end },
                },
        } = at;
        let running = self.line.start(
            resting,
            Occupied::fill(
                start,
                KeeperStart {
                    ring,
                    walker,
                    ends,
                    orders,
                    indication,
                    pend,
                    end,
                },
            ),
            hart,
        );
        KeeperServes {
            running,
            indicated: Indication::EMPTY,
        }
    }

    /// The MAC's handler pends the keeper itself.
    fn came(&self, _serving: &mut KeeperServes<K::Running>) {}

    /// The keeper serves at its own entries.
    fn look(&self, _serving: &mut KeeperServes<K::Running>) {}

    /// The keeper serves at its own entries.
    fn serve(&self, _serving: &mut KeeperServes<K::Running>) {}

    /// The keeper is pended, and raises the port for what it sends down.
    fn went_up(&self, _serving: &KeeperServes<K::Running>, hart: &K::Hart) -> Rest {
        self.line.pend(hart);
        Rest::Signal
    }

    fn needs_stop(&mut self, serving: &mut KeeperServes<K::Running>) -> Signal {
        serving.indicated = serving.indicated.union(self.indication.take());
        match serving.indicated.contains(Indicated::Anomaly) {
            true => Signal::Raised,
            false => Signal::Quiet,
        }
    }

    /// The stop ordered and the keeper's line pended.
    fn stop(
        &mut self,
        serving: KeeperServes<K::Running>,
        hart: &K::Hart,
    ) -> Ending<Ended<Self::Resting, R>, KeeperStops<K::Running>> {
        self.orders.raise(Order::Stop.set());
        self.line.pend(hart);
        Ending::Waits(KeeperStops(serving.running))
    }

    /// The keeper's end, its line retired; what it
    /// indicated and nobody asked for goes with it, since its outcome says it.
    fn poll_ended(
        &mut self,
        KeeperStops(running): KeeperStops<K::Running>,
        hart: &K::Hart,
        cx: &mut Context<'_>,
    ) -> Result<Ended<Self::Resting, R>, KeeperStops<K::Running>> {
        let (ended, end) = self.line.poll_ended(running, cx).map_err(KeeperStops)?;
        let resting = self.line.retire(ended, hart);
        self.indication.take();
        let (
            KeeperEnd {
                ring,
                edge,
                ends,
                orders,
                indication,
                pend,
                record,
                outcome,
                start,
            },
            end,
        ) = end.vacate();
        Ok(Ended {
            at: AtRest {
                resting,
                keeper: KeeperParts {
                    ends,
                    orders,
                    indication,
                    pend,
                    places: KeeperPlaces { start, end },
                },
            },
            ring,
            edge,
            record,
            outcome,
        })
    }
}

/// The ring served by the port's own task, each time it takes units down. It holds nothing between
/// two runs: what serves is its [`TaskServes`].
pub struct TaskServer<R, const LONGEST: usize>(core::marker::PhantomData<fn() -> R>);

impl<R, const LONGEST: usize> TaskServer<R, LONGEST> {
    /// The server of the rings `R`, of units of `LONGEST` octets at most.
    pub const fn new() -> Self {
        Self(core::marker::PhantomData)
    }
}

impl<R, const LONGEST: usize> Default for TaskServer<R, LONGEST> {
    fn default() -> Self {
        Self::new()
    }
}

/// The port's task at work on its ring.
pub struct TaskServes<
    R: KeeperRing<Spares: 'static>,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
> {
    ring: R,
    walker: R::Enabled,
    ends: Ends<'static, 'static, R::Spares, L, LONGEST, DOWN, PLACES>,
    record: KeeperRecord,
    last: Last<R::Control>,
}

/// How the last service ended, and what came behind it.
enum Last<C> {
    /// By this, and the MAC said of no unit since.
    Stopped(Stop),
    /// None was made since the start, or since the MAC said that it received. It stands until one
    /// is: a look that has no free place serves nothing, and the unit has no other word.
    Owed,
    /// With an anomaly: nothing is served after it.
    Anomaly(Anomaly<C>),
}

impl<
    R: KeeperRing<Spares: 'static>,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
> RingServer<L, DOWN, PLACES> for TaskServer<R, LONGEST>
{
    type Ring = R;
    type Hart = ();
    /// Where the spares rest, and the server's ends of the two queues.
    type Resting = Ends<'static, 'static, R::Spares, L, LONGEST, DOWN, PLACES>;
    type Serving = TaskServes<R, L, LONGEST, DOWN, PLACES>;
    type Stops = Infallible;

    /// Nothing is served yet: a walk is owed.
    fn start(
        &mut self,
        at: Self::Resting,
        ring: R,
        walker: R::Enabled,
        (): &(),
    ) -> TaskServes<R, L, LONGEST, DOWN, PLACES> {
        TaskServes {
            ring,
            walker,
            ends: at,
            record: KeeperRecord::default(),
            last: Last::Owed,
        }
    }

    fn came(&self, serving: &mut TaskServes<R, L, LONGEST, DOWN, PLACES>) {
        said();
        match serving.last {
            Last::Stopped(_) | Last::Owed => serving.last = Last::Owed,
            Last::Anomaly(_) => {}
        }
    }

    fn look(&self, serving: &mut TaskServes<R, L, LONGEST, DOWN, PLACES>) {
        match serving.last {
            Last::Stopped(Stop::Walked) if SHADOW => {
                serving.last =
                    match service(&mut serving.ring, &mut serving.ends, &mut serving.record) {
                        Ok((stop, sent)) => {
                            if sent == Sent::Units {
                                unsaid();
                            }
                            Last::Stopped(stop)
                        }
                        Err(anomaly) => Last::Anomaly(anomaly),
                    };
            }
            Last::Stopped(Stop::Walked) | Last::Anomaly(_) => count(5, 1),
            Last::Owed
            | Last::Stopped(Stop::DownFull | Stop::NoSpare | Stop::NoPlace | Stop::Blocked(_)) => {
                count(5, 0);
                RingServer::serve(self, serving);
            }
        }
    }

    fn serve(&self, serving: &mut TaskServes<R, L, LONGEST, DOWN, PLACES>) {
        if let Last::Anomaly(_) = serving.last {
            return;
        }
        serving.record.entries = serving.record.entries.saturating_add(1);
        serving.last = match service(&mut serving.ring, &mut serving.ends, &mut serving.record) {
            Ok((stop, _)) => Last::Stopped(stop),
            Err(anomaly) => Last::Anomaly(anomaly),
        };
    }

    fn went_up(&self, serving: &TaskServes<R, L, LONGEST, DOWN, PLACES>, (): &()) -> Rest {
        match serving.last {
            // The MAC's next receive pends the port.
            Last::Stopped(Stop::Walked) | Last::Anomaly(_) => Rest::Signal,
            Last::Owed
            | Last::Stopped(Stop::DownFull | Stop::NoSpare | Stop::NoPlace | Stop::Blocked(_)) => {
                Rest::Round
            }
        }
    }

    fn needs_stop(&mut self, serving: &mut TaskServes<R, L, LONGEST, DOWN, PLACES>) -> Signal {
        match serving.last {
            Last::Anomaly(_) => Signal::Raised,
            Last::Stopped(_) | Last::Owed => Signal::Quiet,
        }
    }

    fn stop(
        &mut self,
        serving: TaskServes<R, L, LONGEST, DOWN, PLACES>,
        (): &(),
    ) -> Ending<Ended<Self::Resting, R>, Infallible> {
        let TaskServes {
            mut ring,
            walker,
            ends,
            record,
            last,
        } = serving;
        let edge = ring.stop(walker);
        Ending::Ended(Ended {
            at: ends,
            ring,
            edge,
            record,
            outcome: match last {
                Last::Stopped(_) | Last::Owed => KeeperOutcome::Stopped,
                Last::Anomaly(anomaly) => KeeperOutcome::AfterAnomaly(anomaly),
            },
        })
    }

    fn poll_ended(
        &mut self,
        stops: Infallible,
        (): &(),
        _: &mut Context<'_>,
    ) -> Result<Ended<Self::Resting, R>, Infallible> {
        match stops {}
    }
}

/// A measure: a look without a reason walks too, and says what it found.
const SHADOW: bool = false;
/// When a look without a reason found a unit; zero: nothing waits for its word.
static UNSAID: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

fn count(row: usize, at: usize) {
    if let Some(of) = crate::wifi::SERVES.get(row).and_then(|row| row.get(at)) {
        of.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    }
}

fn now() -> u32 {
    #[cfg(target_arch = "riscv32")]
    return oer_portable_machine_riscv::cycle32().count() | 1;
    #[cfg(not(target_arch = "riscv32"))]
    1
}

/// What waits for its word waited for this long; behind 500 us it had none.
fn ends(at: u32) {
    let waited = now().wrapping_sub(at);
    if waited > 160_000 {
        count(4, 0);
    } else {
        count(3, 1);
        if let Some([_, longest]) = crate::wifi::SERVES.get(4) {
            longest.fetch_max(waited, core::sync::atomic::Ordering::Relaxed);
        }
    }
}

fn said() {
    match UNSAID.swap(0, core::sync::atomic::Ordering::Relaxed) {
        0 => {}
        at => ends(at),
    }
}

fn unsaid() {
    count(3, 0);
    match UNSAID.swap(now(), core::sync::atomic::Ordering::Relaxed) {
        0 => {}
        at => ends(at),
    }
}
