//! The engine over the port on the data's level, for the program's life: both built once where
//! they stay, started and stopped as the host asks by the contract's life, and driven by the
//! runtime's pump all the while.

use core::convert::Infallible;
use core::{
    future::{pending, poll_fn},
    mem::MaybeUninit,
    num::NonZeroU8,
    task::{Context, Poll, Waker},
};

use oer_hil_agent::lent;
use oer_hil_services_wifi_port::{
    self as service, Agreed, Away, BroughtUp, BssStarted, ChannelWatched, Forged, GroupHeard, Join,
    Joined, Level, LinesTaken, Listening, Moved, PowerModeSet, Probed, Queues, RateSet, Received,
    Refusal, Reinstalled, Renew, Renewed, Settled, Stay, Stopped, StoppedBy, TakenBack, Width,
};
use oer_ip_espressif_wifi_mac_block::{CHANNEL_BUSY_RATE, transmit::TxInstallation};
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_placement::{Ground, pinned};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::TxPort as _;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Install, PortPools, RadioPort, Released, Retired, RetuneFailed, RetuneFailure, RetunePoll,
    Retuning, Running, Signal, StartFailed, StartFailure, StartPoll, StopFrom, StopPoll, StopRight,
    Stopped as RadioStopped, SupportedChannel, TransmitGate,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    Arrival, EngineGate, FrameEnd, Leaves, Rest as Owed, RxRefusals,
};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, TxList};
use oer_protocols_ieee80211_runtime::data::{self, Came};
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_radio_contracts_installation::branded;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    life::Rights,
    wifi::{Cold, TxSide, radio::RestParts},
};
use oer_soc_espressif_esp32s31_drivers_radio_session::PhyTargets;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_interrupt_table::Line;

use crate::ask::{Ask, AwayFor, Own, Reply, Settling, To, Turn, attempts};
use crate::ends::{EVERYBODY, Ends, Granted, PRIORITY};
use crate::image::{Answer, DataNotify, ends};
use crate::lines::Lines;
use crate::memory::{
    Air, Caps, ENGINE_OCTETS, Fragments, Memory, PORT_OCTETS, ProbeParts, ProbePort, net_end,
};
use crate::nap::{Doze, Word};
use crate::radio::{self, DataTimer, Identity, TaskTimer};
use crate::role::{self, Engine, Layout, On, PEERS};

/// The bound of one [`service::Send`], far above the time of its frames.
const BOUND: Duration = Duration::from_secs(5);
/// The time that a Probe Request leaves to its answer, above the answer's own.
const BETWEEN_PROBES: Duration = Duration::from_millis(10);

/// What the port's task is lent for the program's life, beside its memory.
pub(crate) struct Around {
    /// The right to the MAC's handler.
    pub(crate) wifi_line: Line<crate::image::WifiIrq>,
    pub(crate) identity: Identity,
    pub(crate) cycles: CycleCounter,
    /// The clock of the timer that `serve` waits on, by which the port says when a TSF was zero.
    pub(crate) clock: crate::LevelClock,
    pub(crate) work: Work,
    /// Its word to the radio's session to be away.
    pub(crate) naps: Word,
}

/// Serve the host's commands for good: the port's parts and the engine's memory in their places, and
/// over them one installation behind the other, each until the host asks for the next.
pub(crate) fn serve(
    (around, lines, hart): (&mut Around, &mut Lines, &OnHart<0>),
    memory: Memory,
    waits: &TaskTimer,
) -> impl Future<Output = Infallible> {
    let Memory {
        seen,
        link,
        ring,
        at,
        rx,
        book,
        table,
        arena,
        ground,
        port: of_port,
        air,
        fragments,
        net,
        radios,
        ends,
        key,
        words,
    } = memory;
    // Apart from the call, which keeps nothing of its own: what is named here lies in the future once.
    async move {
        let Around {
            wifi_line,
            identity,
            cycles,
            clock,
            work,
            naps,
        } = around;
        let (sources, mac) = radio::cold(*identity);
        let Some(channel) = channel(crate::channel::CHANNEL) else {
            // The domain permits the channel.
            failed(work).await
        };
        let mut parts = ProbeParts::build(
            of_port.lay(),
            (
                rx,
                RestParts {
                    ring,
                    at,
                    line: wifi_line.closed(hart),
                },
            ),
            (
                Cold {
                    platform: sources,
                    mac,
                    ready_within: radio::READY_WITHIN,
                },
                PhyTargets(crate::transmit_targets()),
                radio::power_limits(),
            ),
            (seen, link),
            (*cycles, *clock),
            channel,
        );
        let mut installation = MaybeUninit::uninit();
        let mut installation = TxInstallation::claim(&mut installation, arena, table);
        let mut over = Over {
            identity: *identity,
            channel,
            cycles: *cycles,
            lines,
            waits,
            fragments,
            naps,
        };
        let ends = Ends::place(ends.lay(), (*identity, net_end(radios)), (net, key), words);
        let mut commands = work;
        let mut released: u32 = 0;
        loop {
            let reply = {
                let (parts, book, installation) = (&mut *parts, &mut *book, &mut *installation);
                let (ground, air, over, ends) = (&mut *ground, &mut *air, &mut over, &mut *ends);
                pinned!(
                    run = branded::<PortPools<Layout>, _>(async move |mint, _grant| {
                        let Install {
                            key,
                            stopped,
                            right,
                            data,
                            gate,
                        } = mint.into_pools();
                        let tx = TxSide {
                            book,
                            installation,
                            air: Air::build(air.lay()),
                        };
                        let mut port = ProbePort::over(Rights::new(key), tx, parts);
                        pinned!(
                            run = engine_over(
                                &mut port,
                                (data, gate, stopped, right),
                                (ground, ends),
                                commands,
                                over
                            )
                        );
                        run.await
                    })
                );
                run.await
            };
            released = released.saturating_add(1);
            commands = reply.answer(Reply::Host(Answer::Reinstalled(Reinstalled::Released {
                released,
            })));
        }
    }
}

/// What every installation is told of the board and lent of the program.
struct Over<'a> {
    identity: Identity,
    channel: SupportedChannel<Caps>,
    cycles: CycleCounter,
    lines: &'a mut Lines,
    waits: &'a TaskTimer,
    fragments: &'a mut Fragments,
    naps: &'a mut Word,
}

/// The host's word for the next installation, to be answered once this one is released.
type Asked<'w> = lent::Owes<'w, 'static, 'static, Ask, Reply, DataNotify>;
/// The data level's end of the console's questions.
pub(crate) type Work = lent::Asks<'static, 'static, Ask, Reply, DataNotify>;

/// The channel `primary`, so wide.
fn wide(primary: u8, width: Width) -> Option<Ghz2_4Channel> {
    let width = match width {
        Width::Mhz20 => ChannelWidth::Mhz20,
        Width::Mhz40 => ChannelWidth::Mhz40Below,
    };
    Ghz2_4Channel::new(primary, width).ok()
}

/// `channel` as the domain permits it, and as the port runs on it.
pub(crate) fn channel(channel: Ghz2_4Channel) -> Option<SupportedChannel<Caps>> {
    SupportedChannel::new(radio::permitted(channel)?)
}

/// The engine in its room over the `port`, for the installation's life: its release, with the host's
/// word that asked for it.
async fn engine_over<'id, 'w>(
    port: &mut ProbePort<'_, '_, 'id>,
    (data, gate, stopped, right): (
        role::Rights<'id>,
        TransmitGate<'id>,
        RadioStopped<'id>,
        StopRight<'id>,
    ),
    (ground, ends): (&mut Ground<ENGINE_OCTETS>, &mut Ends),
    work: &'w mut Work,
    over: &mut Over<'_>,
) -> (Released<'id>, Asked<'w>) {
    let Over {
        identity,
        channel,
        cycles,
        lines,
        waits,
        fragments,
        naps,
    } = over;
    let Some(mut engine) = role::place(
        (ground.lay(), fragments),
        (identity, ends.rates),
        data,
        gate,
    ) else {
        // The factory's addresses are two stations'.
        failed(work).await
    };
    ends.anew(*identity);
    let mut radio = Radio {
        port,
        engine: &mut engine,
        ends,
        identity: *identity,
        owed: Owed::Event,
        refusals: RxRefusals::default(),
        before: 0,
        lines,
        naps,
    };
    let timer = DataTimer::new(waits, *cycles);
    pinned!(run = live(&mut radio, (stopped, right), work, *channel, &timer));
    run.await
}

/// The port and the engine, each in its place, and what is lent to a section.
struct Radio<'a, 'r, 'e, 'p, 'id> {
    port: &'a mut ProbePort<'e, 'p, 'id>,
    engine: &'a mut Engine<'r, 'e, 'p, 'id>,
    ends: &'a mut Ends,
    identity: Identity,
    /// Whether the engine's intake owes a round.
    owed: Owed,
    /// The engine's refusals as they were taken last.
    refusals: RxRefusals,
    /// The chains' ends that the handler had counted as the counts began.
    before: u32,
    lines: &'a mut Lines,
    naps: &'a mut Word,
}

/// The radio's life in one installation: its starts, its stops, the host's commands in between, and
/// the release, which the host asks of a stopped radio.
async fn live<'id, 'w>(
    radio: &mut Radio<'_, '_, '_, '_, 'id>,
    (mut stopped, mut right): (RadioStopped<'id>, StopRight<'id>),
    mut commands: &'w mut Work,
    channel: SupportedChannel<Caps>,
    timer: &DataTimer<'_>,
) -> (Released<'id>, Asked<'w>) {
    let identity = radio.identity;
    // What a stop came to that the port asked for, until the host's word of a stop is answered with it.
    let mut untold: Option<Stopped> = None;
    loop {
        // At rest: a start is awaited.
        let reply = loop {
            let (ask, reply) = lent::next(commands).await;
            commands = match (ask, untold) {
                (Ask::Stop, Some(by_itself)) => {
                    untold = None;
                    reply.answer(Reply::Host(Answer::Stopped(by_itself)))
                }
                // It was asked while the radio ran, and what did not go is withdrawn by this answer.
                (Ask::Settles(_), Some(_)) => {
                    let settled = radio.counted();
                    reply.answer(Reply::Settled(Settling::NeedsStop(settled)))
                }
                (_, Some(_)) => reply.answer(Reply::Refused(Refusal::StoppedItself)),
                (Ask::BringUp, None) => break reply,
                (Ask::Reinstall, None) => {
                    let retired = radio.retires(stopped, timer).await;
                    let rooms = role::ends(radio.on(timer.now()), retired);
                    return (radio.port.release(rooms, right), reply);
                }
                (Ask::WatchMemory(look), None) => {
                    let watched = crate::watch::memory(look, timer).await;
                    reply.answer(Reply::Host(Answer::MemoryWatched(watched)))
                }
                (_, None) => reply.answer(Reply::Refused(Refusal::NotUp)),
            };
        };
        let began = timer.now();
        let earlier = radio.port.own_stops().stops;
        let running = match radio.comes_up(stopped, channel, &mut right, timer).await {
            Ok(run) => run,
            Err((again, level)) => {
                stopped = again;
                commands = reply.answer(Reply::Host(Answer::BroughtUp(BroughtUp::Failed(level))));
                continue;
            }
        };
        let took = timer.now().saturating_duration_since(began);
        radio.flows(&running, timer.now());
        commands = reply.answer(Reply::Host(Answer::BroughtUp(BroughtUp::Up {
            station: identity.station.get().octets(),
            access_point: identity.ap.get().octets(),
            port_octets: count(PORT_OCTETS),
            engine_octets: count(ENGINE_OCTETS),
            start_micros: took.record_micros(),
        })));

        // It runs, until a stop is asked, by the host or by the port.
        let mut run = OnAir::Runs(running);
        let asks = loop {
            let passed = radio.pass(timer, commands.arrived()).await;
            if let Passed::NeedsStop = passed {
                break Asks::Port(commands);
            }
            if let Passed::Asked = passed {
                let (ask, reply) = lent::next(commands).await;
                let answer = match ask {
                    Ask::Stop => break Asks::Host(reply),
                    Ask::BringUp | Ask::Reinstall | Ask::WatchMemory(_) => {
                        Reply::Refused(Refusal::AlreadyUp)
                    }
                    Ask::Join(join) => host(
                        radio.join(join, timer.now()),
                        Answer::Joined(Joined::Joined),
                    ),
                    Ask::Renew(renew) => host(
                        radio.renew(renew, timer.now()),
                        Answer::Renewed(Renewed::Renewed),
                    ),
                    Ask::Agree(at, category) => {
                        Reply::Host(Answer::Agreed(radio.agree(at, category, timer).await))
                    }
                    Ask::StartBss(asked) => host(
                        radio.start_bss(asked, timer.now()),
                        Answer::BssStarted(BssStarted::Started),
                    ),
                    Ask::HearGroup(key) => match radio.probe(Some(key), timer).await {
                        Ok(Some(_)) => Reply::Host(Answer::GroupHeard(GroupHeard::Installed)),
                        Ok(None) => Reply::Host(Answer::GroupHeard(GroupHeard::Hung)),
                        Err(refusal) => Reply::Refused(refusal),
                    },
                    Ask::Own(own, frames) => match (own, radio.sends(own, frames, timer).await) {
                        (_, Err(refusal)) => Reply::Refused(refusal),
                        (Own::Probes, Ok(sent)) => Reply::Host(Answer::Probed(Probed::Sent(sent))),
                        (Own::Forged(_), Ok(sent)) => {
                            Reply::Host(Answer::Forged(Forged::Sent(sent)))
                        }
                    },
                    Ask::Listen(asked) => host(
                        role::listens(radio.on(timer.now()), asked.to),
                        Answer::Listening(Listening::Listens),
                    ),
                    Ask::SetPowerMode(mode) => match radio.says_mode(mode, timer).await {
                        Ok(set) => Reply::Host(Answer::PowerModeSet(set)),
                        Err(refusal) => Reply::Refused(refusal),
                    },
                    Ask::Move(asked) => {
                        let (moved, left) = radio.moves(run, asked, timer).await;
                        run = left;
                        Reply::Host(Answer::Moved(moved))
                    }
                    Ask::SetRate(rate) => {
                        Reply::Host(Answer::RateSet(match radio.ends.rates.goes_at(rate) {
                            Ok(()) => RateSet::Set,
                            Err(refusal) => RateSet::Refused(refusal),
                        }))
                    }
                    Ask::WatchChannel(micros) => {
                        Reply::Host(Answer::ChannelWatched(radio.watches(micros, timer).await))
                    }
                    Ask::Disturb(by) => Reply::Host(Answer::Disturbed(crate::watch::disturbs(by))),
                    Ask::Lines => Reply::Host(Answer::Lines(LinesTaken::Taken(radio.lines.take()))),
                    Ask::Begins(to) => radio.begins(to),
                    Ask::Settles(chains) => Reply::Settled(radio.settling(chains, timer).await),
                    Ask::Leave { at, behind } => radio.leave(at, behind, timer).await,
                    Ask::EndInterface { of, behind } => {
                        radio.end_interface(of, behind, timer).await
                    }
                    Ask::MoveUnder { away, home, behind } => {
                        let (moved, left) =
                            radio.moves_under(run, (away, home), behind, timer).await;
                        run = left;
                        moved
                    }
                    Ask::Nap {
                        away,
                        beats,
                        lead_micros,
                        behind,
                    } => {
                        let times = (beats, Duration::from_micros(lead_micros.into()));
                        let (napped, left) = radio.naps(run, (away, behind), times, timer).await;
                        run = left;
                        napped
                    }
                    Ask::GroupWent => radio.group_went(timer).await,
                    Ask::Relays(over) => radio.relays(over),
                    Ask::RelayWent(over) => radio.relay_went(over, timer).await,
                    Ask::Took => Reply::Took(radio.taken()),
                };
                commands = reply.answer(answer);
            }
        };

        radio.stops(timer.now());
        stopped = radio.goes_down(run, &mut right, timer).await;
        radio.rests(&stopped, timer.now());
        let last = radio.port.last_run();
        let services = last.entries;
        // The record outlives the runs: one of this run came behind its start.
        let own = radio.port.own_stops();
        let anomaly = own.stops != earlier && own.last.ring.is_some();
        let home = radio.is_home(timer).await;
        let by = match asks {
            Asks::Host(_) => StoppedBy::Host,
            Asks::Port(_) => StoppedBy::Port,
        };
        let came_to = Stopped::Stopped {
            home,
            services,
            anomaly,
            by,
        };
        commands = match asks {
            Asks::Host(reply) => reply.answer(Reply::Host(Answer::Stopped(came_to))),
            Asks::Port(work) => {
                untold = Some(came_to);
                work
            }
        };
    }
}

/// The radio, up.
enum OnAir<'id> {
    /// It runs: what opens the gate and asks a retune.
    Runs(Running<'id>),
    /// Its retune is under way, and the port asked for the stop.
    Moving(Retuning<'id>),
    /// Its retune failed.
    Unmoved(RetuneFailed<'id>),
}

/// So long before `at`, or the clock's beginning.
const fn earlier(at: Instant, by: Duration) -> Instant {
    Instant::from_micros(at.as_micros().saturating_sub(by.as_micros()))
}

/// What a nap showed but for the beacon behind it.
#[derive(Default)]
struct Gone {
    shut: u32,
    away: Option<AwayFor>,
}

/// How a pass ended.
enum Passed {
    /// What was waited for beside it came: the host's word, or a time.
    Asked,
    /// The sections that had work ran.
    Turned,
    /// They ran, and the port asks for the radio's stop: it asks in every pass until it has it, so nothing is
    /// waited for any more.
    NeedsStop,
}

impl Passed {
    /// Whether who waits for something else has waited long enough.
    const fn ends(&self) -> bool {
        match self {
            Self::Asked | Self::NeedsStop => true,
            Self::Turned => false,
        }
    }
}

/// Who had the radio stopped, with what he is told by.
enum Asks<'w> {
    /// The host, whose word is answered with it.
    Host(Asked<'w>),
    /// The port. The host hears of it by his next word.
    Port(&'w mut Work),
}

/// The waker of the task that awaits this.
async fn waker() -> Waker {
    poll_fn(|cx| Poll::Ready(cx.waker().clone())).await
}

impl<'r, 'e, 'p, 'id> Radio<'_, 'r, 'e, 'p, 'id> {
    /// A start of the port to its end, the pump's passes in between.
    async fn comes_up(
        &mut self,
        stopped: RadioStopped<'id>,
        channel: SupportedChannel<Caps>,
        right: &mut StopRight<'id>,
        timer: &DataTimer<'_>,
    ) -> Result<Running<'id>, (RadioStopped<'id>, Level)> {
        let waker = waker().await;
        let mut cx = Context::from_waker(&waker);
        self.ends.rates.begins(ends());
        let mut starting = self.port.start(stopped, channel, timer.now());
        loop {
            starting = match self.port.poll_start(starting, &mut cx, timer.now()) {
                Ok(StartPoll::Running(running)) => return Ok(running),
                Ok(StartPoll::Pending(starting)) => starting,
                Err(StartFailed { stopped, cause }) => {
                    let level = match cause {
                        StartFailure::Radio => Level::Radio,
                        StartFailure::Mac => Level::Mac,
                        StartFailure::Channel => Level::Channel,
                    };
                    return Err((stopped, level));
                }
            };
            if self.pass(timer, pending()).await.ends() {
                let from = StopFrom::Starting(starting);
                return Err((self.falls(from, right, timer).await, Level::Stopped));
            }
        }
    }

    /// A stop of the port to its end, the pump's passes in between.
    async fn goes_down(
        &mut self,
        run: OnAir<'id>,
        right: &mut StopRight<'id>,
        timer: &DataTimer<'_>,
    ) -> RadioStopped<'id> {
        let from = match run {
            OnAir::Runs(running) => StopFrom::Running(running),
            OnAir::Moving(retuning) => StopFrom::Retuning(retuning),
            OnAir::Unmoved(failed) => StopFrom::RetuneFailed(failed),
        };
        self.falls(from, right, timer).await
    }

    async fn falls(
        &mut self,
        from: StopFrom<'id>,
        right: &mut StopRight<'id>,
        timer: &DataTimer<'_>,
    ) -> RadioStopped<'id> {
        let waker = waker().await;
        let mut cx = Context::from_waker(&waker);
        let mut stopping = self.port.stop(right, from);
        loop {
            stopping = match self.port.poll_stop(stopping, &mut cx, timer.now()) {
                StopPoll::Stopped(stopped) => return stopped,
                StopPoll::Pending(stopping) => stopping,
            };
            let _turned = self.pass(timer, pending()).await;
        }
    }

    /// The radio moved as `asked`: the gate shut behind the chain on the air, the retune to its end
    /// and the gate open there, the pump's passes in between.
    async fn moves(
        &mut self,
        run: OnAir<'id>,
        asked: service::Move,
        timer: &DataTimer<'_>,
    ) -> (Moved, OnAir<'id>) {
        let OnAir::Runs(running) = run else {
            return (Moved::Refused(Refusal::NotUp), run);
        };
        let refused = |refusal| Moved::Refused(refusal);
        let Some(to) = wide(asked.to, asked.width).and_then(channel) else {
            return (refused(Refusal::Channel), OnAir::Runs(running));
        };
        let leaves = match asked.stay {
            Stay::Home => Leaves::Home,
            Stay::Away | Stay::Back => Leaves::Station,
        };
        let arrival = match asked.stay {
            Stay::Home | Stay::Away => Arrival::There(leaves),
            Stay::Back => Arrival::Home,
        };
        let began = timer.now();
        let left = match self.engine.gate_now() {
            EngineGate::Open(open) => open.leaves(&leaves, self.port, began),
            // An earlier move hung.
            EngineGate::Closing | EngineGate::Shut(_) => {
                return (Moved::Hung, OnAir::Runs(running));
            }
        };
        let Ok(owed) = left else {
            return (refused(Refusal::Stays), OnAir::Runs(running));
        };
        self.owed = self.owed.and(owed);
        let Some(until) = began.checked_add(BOUND) else {
            return (refused(Refusal::StepFailed), OnAir::Runs(running));
        };
        while !matches!(self.engine.gate_now(), EngineGate::Shut(_)) {
            if self.pass(timer, timer.wait_until(until)).await.ends() {
                return (Moved::Hung, OnAir::Runs(running));
            }
        }
        let shut = timer.now();
        let waker = waker().await;
        let mut cx = Context::from_waker(&waker);
        let mut retuning = self.port.retune(running, to, shut);
        let running = loop {
            retuning = match self.port.poll_retune(retuning, &mut cx, timer.now()) {
                Ok(RetunePoll::Running(running)) => break running,
                Ok(RetunePoll::Pending(retuning)) => retuning,
                Err(RetuneFailure { failed, cause: _ }) => {
                    return (Moved::Failed, OnAir::Unmoved(failed));
                }
            };
            if self.pass(timer, pending()).await.ends() {
                return (Moved::Failed, OnAir::Moving(retuning));
            }
        };
        let now = timer.now();
        if let EngineGate::Shut(gate) = self.engine.gate_now() {
            let (_arrived, owed) = gate.arrives(&arrival, &running, self.port, now);
            self.owed = self.owed.and(owed);
        }
        let moved = Moved::Moved {
            shut_micros: shut.saturating_duration_since(began).record_micros(),
            tuned_micros: now.saturating_duration_since(shut).record_micros(),
        };
        (moved, OnAir::Runs(running))
    }

    /// The installation retired once every unit and every buffer is home, the pump's passes in
    /// between.
    async fn retires(&mut self, stopped: RadioStopped<'id>, timer: &DataTimer<'_>) -> Retired<'id> {
        loop {
            let home = poll_fn(|cx| Poll::Ready(self.port.poll_units_home(cx))).await;
            if let Poll::Ready(units) = home {
                return self.port.retire(stopped, units);
            }
            let _turned = self.pass(timer, pending()).await;
        }
    }

    /// Whether every unit and every buffer of the port came home within the bound: the network gives back
    /// what it was lent as it hears of the links' ends.
    async fn is_home(&mut self, timer: &DataTimer<'_>) -> bool {
        let Some(until) = timer.now().checked_add(BOUND) else {
            return false;
        };
        loop {
            if poll_fn(|cx| Poll::Ready(self.port.poll_units_home(cx).is_ready())).await {
                return true;
            }
            if self.pass(timer, timer.wait_until(until)).await.ends() {
                return false;
            }
        }
    }

    /// One pass of the pump, let go when `asked` ends first.
    async fn pass(&mut self, timer: &DataTimer<'_>, asked: impl Future<Output = ()>) -> Passed {
        let came = {
            let net = &mut *self.ends.net;
            pinned!(mut came = data::wait(self.engine, self.port, net, self.owed, timer));
            pinned!(mut asked = asked);
            // The first `Ready` ends the wait: neither is polled after its end.
            poll_fn(|cx| {
                if asked.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(None);
                }
                came.as_mut().poll(cx).map(Some)
            })
            .await
        };
        match came {
            None => Passed::Asked,
            Some(came) => {
                self.turn(came, timer);
                match came.port.needs_stop {
                    Signal::Raised => Passed::NeedsStop,
                    Signal::Quiet => Passed::Turned,
                }
            }
        }
    }

    /// The sections that have work of what `came`.
    fn turn(&mut self, came: Came, timer: &DataTimer<'_>) {
        self.ends.net.needs_stop |= came.port.needs_stop.is_raised();
        self.ends.rates.section(ends());
        let mut turn = self.ends.turn(self.port, timer.now());
        self.owed = data::turn(self.engine, self.owed, came, &mut turn);
        self.lines.pass(ends());
    }

    /// The engine with what a section of the host's is lent.
    const fn on(&mut self, now: Instant) -> On<'_, 'r, 'e, 'p, 'id> {
        On {
            engine: self.engine,
            ends: self.ends,
            port: self.port,
            now,
        }
    }

    /// The radio runs: the data flows, the gate open.
    fn flows(&mut self, running: &Running<'id>, now: Instant) {
        role::flows(self.engine, running);
        if let Some(owed) = role::opens(self.on(now), running) {
            self.owed = owed;
        }
    }

    /// The data stops, before the radio does.
    fn stops(&mut self, now: Instant) {
        if let Some(owed) = role::stops(self.on(now)) {
            self.owed = owed;
        }
    }

    /// The radio stopped: the data's places rest, and the counts begin anew.
    fn rests(&mut self, stopped: &RadioStopped<'id>, now: Instant) {
        role::rests(self.on(now), stopped);
        role::end_bss(self.on(now));
        self.ends.net.needs_stop = false;
        self.owed = Owed::Event;
    }

    /// Link a peer, its key written when it has one.
    fn join(&mut self, join: Join, now: Instant) -> Result<(), Refusal> {
        let own = role::own(&self.identity, join.at);
        let owed = role::join(self.on(now), &join, own)?;
        self.owed = self.owed.and(owed);
        Ok(())
    }

    /// Start the access point's BSS with its group.
    fn start_bss(&mut self, asked: service::StartBss, now: Instant) -> Result<(), Refusal> {
        let owed = role::start_bss(self.on(now), asked.group)?;
        self.owed = self.owed.and(owed);
        Ok(())
    }

    /// Send one Probe Request of the station's, behind the group key `key` when there is one: what
    /// it came to, or nothing within the bound.
    async fn probe(
        &mut self,
        key: Option<service::Key>,
        timer: &DataTimer<'_>,
    ) -> Result<Option<FrameEnd>, Refusal> {
        let own = self.identity.station.get().octets();
        let before = ends();
        let owed = role::probe(self.on(timer.now()), own, key)?;
        self.ended(owed, before, timer).await
    }

    /// The end of the frame of the station's whose sending left `owed`, and which went behind `before` ends; `None` where the
    /// port asked for its stop first.
    async fn ended(
        &mut self,
        owed: Owed,
        before: u32,
        timer: &DataTimer<'_>,
    ) -> Result<Option<FrameEnd>, Refusal> {
        let until = timer.now().checked_add(BOUND).ok_or(Refusal::StepFailed)?;
        self.owed = self.owed.and(owed);
        loop {
            let (owed, end) = role::probed(self.on(timer.now()));
            self.owed = self.owed.and(owed);
            if end.is_some() {
                self.ends.rates.apart(ends().wrapping_sub(before));
                return Ok(end);
            }
            if self.pass(timer, timer.wait_until(until)).await.ends() {
                return Ok(None);
            }
        }
    }

    /// Tell the station's access point that it is in `mode`: whether it heard.
    async fn says_mode(
        &mut self,
        mode: service::PowerMode,
        timer: &DataTimer<'_>,
    ) -> Result<PowerModeSet, Refusal> {
        let until = timer.now().checked_add(BOUND).ok_or(Refusal::StepFailed)?;
        let owed = role::says_mode(self.on(timer.now()), mode)?;
        self.owed = self.owed.and(owed);
        loop {
            let (owed, end) = role::told_mode(self.on(timer.now()));
            self.owed = self.owed.and(owed);
            match end {
                Some(FrameEnd::Delivered) => return Ok(PowerModeSet::Told),
                Some(FrameEnd::NotAcknowledged | FrameEnd::NotSent(_)) => {
                    return Ok(PowerModeSet::Untold);
                }
                None => {}
            }
            if self.pass(timer, timer.wait_until(until)).await.ends() {
                return Ok(PowerModeSet::Untold);
            }
        }
    }

    /// Send `frames` of `own`, one as the other ended: how many went. An access point answers one Probe Request at a time, so
    /// each goes behind the time that the last one's answer has.
    async fn sends(
        &mut self,
        own: Own,
        frames: u16,
        timer: &DataTimer<'_>,
    ) -> Result<u16, Refusal> {
        if !(1..=service::MOST_FRAMES).contains(&frames) {
            return Err(Refusal::Frames);
        }
        let mut went = 0_u16;
        for number in 0..frames {
            let end = match own {
                Own::Probes => self.probe(None, timer).await?,
                Own::Forged(asked) => {
                    let from = service::forged(asked.first.wrapping_add(number));
                    let before = ends();
                    let owed = role::forge(self.on(timer.now()), from, &asked)?;
                    self.ended(owed, before, timer).await?
                }
            };
            match end {
                // Nobody answers a Probe Request, and nobody hears who answers a forged frame.
                Some(FrameEnd::Delivered | FrameEnd::NotAcknowledged) => {
                    went = went.saturating_add(1)
                }
                Some(FrameEnd::NotSent(_)) => {}
                None => break,
            }
            let behind = match own {
                Own::Probes => timer.now().checked_add(BETWEEN_PROBES),
                Own::Forged(_) => None,
            };
            while let Some(until) = behind.filter(|until| timer.now() < *until) {
                if let Passed::NeedsStop = self.pass(timer, timer.wait_until(until)).await {
                    return Ok(went);
                }
            }
        }
        Ok(went)
    }

    /// Frames for `to` are to go, by its address: what settles is counted from here on.
    fn begins(&mut self, to: To) -> Reply {
        let address = match to {
            To::Group => match self.ends.net.group() {
                Some(_) => Ok(EVERYBODY),
                None => Err(Refusal::NoGroup),
            },
            To::Peer(at) => role::numbered(at)
                .and_then(|peer| self.ends.net.address(peer).ok_or(Refusal::NotLinked)),
        };
        match address {
            Ok(address) => {
                self.counts();
                Reply::Began(address)
            }
            Err(refusal) => Reply::Refused(refusal),
        }
    }

    /// The counts of what settles begin anew.
    fn counts(&mut self) {
        self.ends.rates.settled.set(Settled::default());
        self.ends.losses.lost = 0;
        self.before = ends();
    }

    /// What settled since then.
    fn counted(&self) -> Settled {
        Settled {
            lost: self.ends.losses.lost,
            ..self.ends.rates.settled.get()
        }
    }

    /// Wait until none of `lists` has a frame in the port: whether that was within the bound.
    async fn went(&mut self, lists: &[TxList<PEERS>], timer: &DataTimer<'_>) -> bool {
        let Some(until) = timer.now().checked_add(BOUND) else {
            return false;
        };
        loop {
            // A buffer that the network has or has just answered is lent until the engine takes it.
            let empty = lists.iter().all(|list| {
                let now = self.port.queue(*list);
                now.laid.get() == 0 && now.lent.get() == 0
            });
            if empty {
                return true;
            }
            if self.pass(timer, timer.wait_until(until)).await.ends() {
                return false;
            }
        }
    }

    /// Wait until the group's frames went. No rate controller learns of one.
    async fn group_went(&mut self, timer: &DataTimer<'_>) -> Reply {
        let Some(group) = self.ends.net.group() else {
            return Reply::Refused(Refusal::NoGroup);
        };
        if !self
            .went(&[QueueId::new(group, PRIORITY).list()], timer)
            .await
        {
            return Reply::Hung;
        }
        let ends = ends().wrapping_sub(self.before);
        self.ends.rates.apart(ends);
        Reply::GroupWent { ends }
    }

    /// Ask peer `at` for an agreement, and begin it as the peer grants it.
    async fn agree(
        &mut self,
        at: u8,
        category: service::Category,
        timer: &DataTimer<'_>,
    ) -> Agreed {
        match self.agrees(at, category, timer).await {
            Ok(agreed) => agreed,
            Err(refusal) => Agreed::Refused(refusal),
        }
    }

    async fn agrees(
        &mut self,
        at: u8,
        category: service::Category,
        timer: &DataTimer<'_>,
    ) -> Result<Agreed, Refusal> {
        let until = timer.now().checked_add(BOUND).ok_or(Refusal::StepFailed)?;
        let own = role::own(&self.identity, at).get().octets();
        let peer = self
            .ends
            .net
            .address(role::numbered(at)?)
            .ok_or(Refusal::NotLinked)?;
        let before = ends();
        let priority = crate::ends::priority_of(category);
        let owed = role::names(self.on(timer.now()), at, priority)?;
        self.owed = self.owed.and(owed);
        let first = loop {
            if let Some(first) = role::next(self.on(timer.now()), at)? {
                break first;
            }
            if self.pass(timer, timer.wait_until(until)).await.ends() {
                return Ok(Agreed::Hung);
            }
        };
        self.ends.told.granted = Granted::Waits;
        let owed = role::asks(self.on(timer.now()), at, (own, peer), (priority, first))?;
        self.owed = self.owed.and(owed);
        let mut went = false;
        let granted = loop {
            let (owed, end) = role::asked(self.on(timer.now()));
            self.owed = self.owed.and(owed);
            went |= end.is_some();
            // The answer may come before the end of the request is told.
            let granted = self.ends.told.granted;
            if went && !matches!(granted, Granted::Waits) {
                break granted;
            }
            if self.pass(timer, timer.wait_until(until)).await.ends() {
                break Granted::Waits;
            }
        };
        let window = match granted {
            Granted::Window(window) => Some(window),
            Granted::None | Granted::Waits => None,
        };
        let owed = role::unnames(self.on(timer.now()), at, window)?;
        self.owed = self.owed.and(owed);
        self.ends.rates.apart(ends().wrapping_sub(before));
        Ok(match granted {
            Granted::Window(window) => Agreed::Agreed {
                window: window.get(),
            },
            Granted::None => Agreed::Declined,
            Granted::Waits => Agreed::Hung,
        })
    }

    /// How busy the channel is, window behind window of `micros`: the radio goes on meanwhile.
    async fn watches(&mut self, micros: u32, timer: &DataTimer<'_>) -> ChannelWatched {
        let mut windows = [service::Window::default(); service::WINDOWS];
        for window in &mut windows {
            let began = timer.now();
            let Some(first) = self.port.channel_busy() else {
                return ChannelWatched::Refused(Refusal::NotUp);
            };
            let until = began.saturating_add(Duration::from_micros(micros.into()));
            while timer.now() < until {
                if let Passed::NeedsStop = self.pass(timer, timer.wait_until(until)).await {
                    return ChannelWatched::Refused(Refusal::StoppedItself);
                }
            }
            let Some(last) = self.port.channel_busy() else {
                return ChannelWatched::Refused(Refusal::NotUp);
            };
            *window = service::Window {
                lasted: timer.now().saturating_duration_since(began).record_micros(),
                busy: CHANNEL_BUSY_RATE
                    .time_down(last.since(first).wide())
                    .record_micros(),
            };
        }
        ChannelWatched::Watched(windows)
    }

    /// Put another key in the place of a peer's.
    fn renew(&mut self, renew: Renew, now: Instant) -> Result<(), Refusal> {
        let owed = role::renew(self.on(now), renew)?;
        self.owed = self.owed.and(owed);
        Ok(())
    }

    /// Frames of the first two peers are to go on to each other, by their addresses.
    fn relays(&mut self, over: Queues) -> Reply {
        let address = |at| {
            let peer = role::numbered(at)?;
            self.ends.net.address(peer).ok_or(Refusal::NotLinked)
        };
        let (one, other) = match (address(0), address(1)) {
            (Ok(one), Ok(other)) => (one, other),
            (Err(refusal), _) | (_, Err(refusal)) => return Reply::Refused(refusal),
        };
        self.counts();
        self.ends.rates.attempts.set(attempts(over));
        Reply::Relays([one, other])
    }

    /// Wait until what the network forwarded by `over` settled.
    async fn relay_went(&mut self, over: Queues, timer: &DataTimer<'_>) -> Reply {
        let list = |at, two| {
            let priority = match over {
                Queues::One => PRIORITY,
                Queues::Two => two,
            };
            role::numbered(at).map(|peer| QueueId::new(peer, priority).list())
        };
        let lists = match (list(0, WmmUserPriority::UP6), list(1, WmmUserPriority::UP5)) {
            (Ok(one), Ok(other)) => [one, other],
            (Err(refusal), _) | (_, Err(refusal)) => return Reply::Refused(refusal),
        };
        let went = self.went(&lists, timer).await;
        self.ends.rates.attempts.set(NonZeroU8::MIN);
        if went {
            Reply::RelayWent(self.counted())
        } else {
            Reply::Hung
        }
    }

    /// End the link of peer `at` while a chain of the frames that go is on the air: the network writes them
    /// from another level, so there may be none for a moment. The peer's key leaves once that chain has
    /// ended.
    async fn leave(&mut self, at: u8, behind: u16, timer: &DataTimer<'_>) -> Reply {
        let list = match role::numbered(at) {
            Ok(peer) => QueueId::new(peer, PRIORITY).list(),
            Err(refusal) => return Reply::Refused(refusal),
        };
        let settled = match self.settling(behind, timer).await {
            Settling::Settled(settled) => settled,
            hung @ (Settling::Hung(_) | Settling::NeedsStop(_)) => return Reply::Settled(hung),
        };
        let Some(until) = timer.now().checked_add(BOUND) else {
            return Reply::Settled(Settling::Hung(settled));
        };
        while self.port.queue(list).out.get() == 0 {
            if self.pass(timer, timer.wait_until(until)).await.ends() {
                return Reply::Settled(Settling::Hung(self.counted()));
            }
        }
        let settled = self.counted();
        match self.unlink(at, timer.now()) {
            Ok(on_the_air) => Reply::Left {
                settled,
                on_the_air,
            },
            Err(refusal) => Reply::Refused(refusal),
        }
    }

    /// End one interface while frames go to a peer of the other: the time that the end took.
    async fn end_interface(
        &mut self,
        of: service::Interface,
        behind: u16,
        timer: &DataTimer<'_>,
    ) -> Reply {
        let hung @ (Settling::Hung(_) | Settling::NeedsStop(_)) =
            self.settling(behind, timer).await
        else {
            return self
                .ends_interface(of, timer)
                .await
                .unwrap_or_else(Reply::Refused);
        };
        Reply::Settled(hung)
    }

    async fn ends_interface(
        &mut self,
        of: service::Interface,
        timer: &DataTimer<'_>,
    ) -> Result<Reply, Refusal> {
        let began = timer.now();
        let until = began.checked_add(BOUND).ok_or(Refusal::StepFailed)?;
        let owed = role::ends_interface(self.on(began), of)?;
        self.owed = self.owed.and(owed);
        loop {
            let (owed, now) = role::interface_now(self.on(timer.now()), of);
            self.owed = self.owed.and(owed);
            if now == role::InterfaceNow::Ended {
                let took = timer.now().saturating_duration_since(began);
                return Ok(Reply::Ended {
                    micros: u32::try_from(took.as_micros()).unwrap_or(u32::MAX),
                });
            }
            if self.pass(timer, timer.wait_until(until)).await.ends() {
                return Ok(Reply::Hung);
            }
        }
    }

    /// The radio away and back while frames go.
    async fn moves_under(
        &mut self,
        mut run: OnAir<'id>,
        (away, home): (u8, u8),
        behind: u16,
        timer: &DataTimer<'_>,
    ) -> (Reply, OnAir<'id>) {
        let hung = self.settling(behind, timer).await;
        if !matches!(hung, Settling::Settled(_)) {
            return (Reply::Settled(hung), run);
        }
        let (mut shut, mut there, mut back) = (0, 0, 0);
        for (to, stay) in [(away, Stay::Away), (home, Stay::Back)] {
            let (moved, left) = self
                .moves(
                    run,
                    service::Move {
                        to,
                        width: Width::Mhz20,
                        stay,
                    },
                    timer,
                )
                .await;
            run = left;
            match (moved, stay) {
                (
                    Moved::Moved {
                        shut_micros,
                        tuned_micros,
                    },
                    Stay::Away,
                ) => (shut, there) = (shut_micros, tuned_micros),
                (Moved::Moved { tuned_micros, .. }, Stay::Home | Stay::Back) => back = tuned_micros,
                (Moved::Refused(refusal), _) => return (Reply::Refused(refusal), run),
                (Moved::Hung | Moved::Failed, _) => return (Reply::Hung, run),
            }
        }
        let reply = Reply::CameBack {
            shut_micros: shut,
            tuned_micros: [there, back],
        };
        (reply, run)
    }

    /// Behind what was sent, away from the last beacon until ahead of the one `beats` later, and a wait for that one.
    async fn naps(
        &mut self,
        run: OnAir<'id>,
        (away, behind): (Away, u16),
        (beats, lead): (u8, Duration),
        timer: &DataTimer<'_>,
    ) -> (Reply, OnAir<'id>) {
        if !cfg!(feature = "naps") {
            return (Reply::Refused(Refusal::Role), run);
        }
        let Settling::Settled(settled) = self.settling(behind, timer).await else {
            return (Reply::Hung, run);
        };
        let OnAir::Runs(running) = run else {
            return (Reply::Refused(Refusal::NotUp), run);
        };
        let beat = Duration::from_micros(service::BEACON_MICROS.into());
        // The last one may be of another nap long ago.
        let fresh = earlier(timer.now(), beat);
        let Some(last) = self
            .beacon_behind(fresh, beat.saturating_mul(3), timer)
            .await
        else {
            return (Reply::Hung, OnAir::Runs(running));
        };
        let due = last.saturating_add(beat.saturating_mul(beats.into()));
        let until = earlier(due, lead);
        let passes = crate::nap::passes();
        let (gone, running) = match away {
            Away::Runs => {
                while timer.now() < until {
                    if let Passed::NeedsStop = self.pass(timer, timer.wait_until(until)).await {
                        return (Reply::Hung, OnAir::Runs(running));
                    }
                }
                (Gone::default(), running)
            }
            Away::Quiet | Away::Closed => {
                let doze = Doze {
                    until,
                    closes: away == Away::Closed,
                };
                match self.goes(running, doze, timer).await {
                    Ok(gone) => gone,
                    Err(run) => return (Reply::Hung, run),
                }
            }
        };
        let back = timer.now().saturating_duration_since(until).record_micros();
        let waits = Duration::from_micros(service::NAP_WAITS_MICROS.into());
        let within = due
            .saturating_add(waits)
            .saturating_duration_since(timer.now());
        let heard = self.read_beacon(until, within, timer).await;
        let turn = Turn {
            shut: gone.shut,
            away: gone.away,
            back,
            behind: heard.map(|at| at.saturating_duration_since(due).record_micros()),
            passes: crate::nap::passes().wrapping_sub(passes),
        };
        (Reply::Napped(settled, turn), OnAir::Runs(running))
    }

    /// The gate shut, the MAC quiet, the session away for `doze`, and all of it back.
    async fn goes(
        &mut self,
        running: Running<'id>,
        doze: Doze,
        timer: &DataTimer<'_>,
    ) -> Result<(Gone, Running<'id>), OnAir<'id>> {
        let Some(home) = channel(crate::channel::CHANNEL) else {
            return Err(OnAir::Runs(running));
        };
        let began = timer.now();
        let left = match self.engine.gate_now() {
            EngineGate::Open(open) => open.leaves(&Leaves::Station, self.port, began),
            EngineGate::Closing | EngineGate::Shut(_) => return Err(OnAir::Runs(running)),
        };
        let Ok(owed) = left else {
            return Err(OnAir::Runs(running));
        };
        self.owed = self.owed.and(owed);
        let bound = began.saturating_add(BOUND);
        while !matches!(self.engine.gate_now(), EngineGate::Shut(_)) {
            if self.pass(timer, timer.wait_until(bound)).await.ends() {
                return Err(OnAir::Runs(running));
            }
        }
        let shut = timer.now();
        let waker = waker().await;
        let mut cx = Context::from_waker(&waker);
        let mut retuning = self.port.retune(running, home, shut);
        // The first poll that waits has the MAC quiet and the channel asked. The session runs below this level, so it
        // finds both questions.
        let Word::Home(asks) = core::mem::replace(self.naps, Word::Out) else {
            return Err(OnAir::Moving(retuning));
        };
        retuning = match self.port.poll_retune(retuning, &mut cx, timer.now()) {
            Ok(RetunePoll::Running(running)) => return Err(OnAir::Runs(running)),
            Ok(RetunePoll::Pending(retuning)) => retuning,
            Err(RetuneFailure { failed, cause: _ }) => return Err(OnAir::Unmoved(failed)),
        };
        let asked = asks.ask(doze);
        let running = loop {
            if let Passed::NeedsStop = self.pass(timer, pending()).await {
                return Err(OnAir::Moving(retuning));
            }
            retuning = match self.port.poll_retune(retuning, &mut cx, timer.now()) {
                Ok(RetunePoll::Running(running)) => break running,
                Ok(RetunePoll::Pending(retuning)) => retuning,
                Err(RetuneFailure { failed, cause: _ }) => return Err(OnAir::Unmoved(failed)),
            };
        };
        if let EngineGate::Shut(gate) = self.engine.gate_now() {
            let (_arrived, owed) = gate.arrives(&Arrival::Home, &running, self.port, timer.now());
            self.owed = self.owed.and(owed);
        }
        // The channel is answered behind the nap.
        let Ok((Ok(Some(dozed)), asks)) = asked.try_answered() else {
            return Err(OnAir::Runs(running));
        };
        *self.naps = Word::Home(asks);
        let micros =
            |from: Instant, to: Instant| to.saturating_duration_since(from).record_micros();
        let gone = Gone {
            shut: micros(began, shut),
            away: Some(AwayFor {
                closes: micros(shut, dozed.closed),
                rested: micros(dozed.closed, dozed.begins),
                late: micros(doze.until, dozed.begins),
                wakes: micros(dozed.begins, dozed.open),
                raised: dozed.raised,
                raised_bits: dozed.raised_bits,
            }),
        };
        Ok((gone, running))
    }

    /// The time of a beacon that was read behind `behind`, waited for so long.
    async fn beacon_behind(
        &mut self,
        behind: Instant,
        within: Duration,
        timer: &DataTimer<'_>,
    ) -> Option<Instant> {
        let _read = self.read_beacon(behind, within, timer).await?;
        let (read, late) = self.ends.told.beacon?;
        Some(earlier(read, late))
    }

    /// When a beacon was read behind `behind`, waited for so long.
    async fn read_beacon(
        &mut self,
        behind: Instant,
        within: Duration,
        timer: &DataTimer<'_>,
    ) -> Option<Instant> {
        let until = timer.now().saturating_add(within);
        loop {
            if let Some((read, _)) = self.ends.told.beacon.filter(|(read, _)| *read > behind) {
                return Some(read);
            }
            if timer.now() >= until {
                return None;
            }
            if let Passed::NeedsStop = self.pass(timer, timer.wait_until(until)).await {
                return None;
            }
        }
    }

    /// The chains that the port took back in the run.
    fn taken_back(&self) -> TakenBack {
        let counts = self.port.transmit_counts();
        TakenBack {
            timed_out: counts.timed_out,
            edge_missed: counts.edge_missed,
            gate_closed: counts.gate_closed,
            rts_unnamed: counts.rts_unnamed,
        }
    }

    /// End the link of peer `at`: the frames of the chain that is out.
    fn unlink(&mut self, at: u8, now: Instant) -> Result<u32, Refusal> {
        let out = self
            .port
            .queue(QueueId::new(role::numbered(at)?, PRIORITY).list())
            .out;
        let owed = role::unlink(self.on(now), at)?;
        self.owed = self.owed.and(owed);
        Ok(count(out.get()))
    }

    /// Wait until `chains` settled since the counts began.
    async fn settling(&mut self, chains: u16, timer: &DataTimer<'_>) -> Settling {
        let Some(until) = timer.now().checked_add(BOUND) else {
            return Settling::Hung(self.counted());
        };
        loop {
            let settled = self.counted();
            if self.ends.net.needs_stop {
                return Settling::NeedsStop(settled);
            }
            if ended(&settled) >= chains {
                return Settling::Settled(settled);
            }
            if timer.now() >= until {
                return Settling::Hung(settled);
            }
            let _passed = self.pass(timer, timer.wait_until(until)).await;
        }
    }

    /// What this level counts of what was received since it was asked last.
    fn taken(&mut self) -> Received {
        let before = self.refusals;
        let now = role::refusals(self.engine).unwrap_or(before);
        self.refusals = now;
        let probe_responses = core::mem::take(&mut self.ends.told.probe_responses);
        let beacons = core::mem::take(&mut self.ends.told.beacons);
        Received {
            probe_responses,
            beacons,
            taken_back: self.taken_back(),
            earlier_key: now.earlier_key.saturating_sub(before.earlier_key),
            refused: others(&now).saturating_sub(others(&before)),
            needs_stop: self.ends.net.needs_stop,
            ..Received::default()
        }
    }
}

/// The refusals but those of an earlier key.
fn others(refusals: &RxRefusals) -> u16 {
    let RxRefusals {
        earlier_key: _,
        link_held,
        no_link,
        no_place_to_wait,
        late,
        foreign,
        unverified,
        no_key,
        replayed,
        duplicate,
        own,
        aggregated_eapol,
        fragment,
        undecapsulable,
        amsdu_addresses,
        no_agreement,
        reorder,
    } = *refusals;
    [
        link_held,
        no_link,
        no_place_to_wait,
        late,
        foreign,
        unverified,
        no_key,
        replayed,
        duplicate,
        own,
        aggregated_eapol,
        fragment,
        undecapsulable,
        amsdu_addresses,
        no_agreement,
        reorder,
    ]
    .into_iter()
    .fold(0, u16::saturating_add)
}

/// What `done` came to, `answer` the host's where it was done.
fn host(done: Result<(), Refusal>, answer: Answer) -> Reply {
    match done {
        Ok(()) => Reply::Host(answer),
        Err(refusal) => Reply::Refused(refusal),
    }
}

/// A count or a size of this chip.
fn count(size: usize) -> u32 {
    u32::try_from(size).unwrap_or(u32::MAX)
}

/// The radio's start failed at a step: every command is refused until the next boot.
async fn failed(mut commands: &mut Work) -> ! {
    loop {
        let (_, reply) = lent::next(commands).await;
        commands = reply.answer(Reply::Refused(Refusal::StepFailed));
    }
}

/// The frames that `settled` is of: a frame a chain, and of aggregates those that nobody waits for
/// any more.
const fn ended(settled: &Settled) -> u16 {
    if settled.aggregates == 0 {
        settled.by_interrupt.saturating_add(settled.otherwise)
    } else {
        settled.acknowledged.saturating_add(settled.lost)
    }
}
