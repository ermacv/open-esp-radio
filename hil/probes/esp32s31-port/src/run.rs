//! The engine over the port on the radio's level, for the program's life: both built once where
//! they stay, started and stopped as the host asks by the contract's life, and driven by the
//! runtime's pump all the while.

use core::{
    future::{pending, poll_fn},
    mem::MaybeUninit,
    num::NonZeroU8,
    task::{Context, Poll, Waker},
};

use oer_hil_agent::lent;
use oer_hil_services_wifi_port::{
    self as service, Agreed, BroughtUp, BssStarted, Command, Ending, GroupHeard, GroupSent,
    InterfaceEnded, Join, Joined, Leave, Left, Level, LinesTaken, Listening, Moved, MovedUnder,
    Pace, Probed, Queues, RateSet, Received, Refusal, Reinstalled, Relayed, Relays, Renew, Renewed,
    Sent, Settled, Stay, Stopped, Taken, TakenBack,
};
use oer_ip_espressif_wifi_mac_block::transmit::TxInstallation;
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_placement::{Ground, pinned};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::TxPort as _;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Install, PortPools, RadioPort, Released, Retired, RetuneFailed, RetuneFailure, RetunePoll,
    Running, StartFailed, StartFailure, StartPoll, StopFrom, StopPoll, StopRight,
    Stopped as RadioStopped, SupportedChannel, TransmitGate,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    Arrival, EngineGate, FrameEnd, Leaves, Peer, Rest as Owed, RxRefusals,
};
use oer_protocols_ieee80211_core_datapath::queues::QueueId;
use oer_protocols_ieee80211_runtime::data::{self, Came};
use oer_protocols_ieee80211_wire::channel::Ghz2_4Channel;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_radio_contracts_installation::branded;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    KeeperOutcome,
    life::Rights,
    wifi::{Cold, TxSide, radio::RestParts},
};
use oer_soc_espressif_esp32s31_drivers_radio_session::PhyTargets;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_interrupt_table::Line;

use crate::ends::{Ends, Granted, Net, PRIORITY, priority_of};
use crate::image::{Answer, RadioNotify, ends};
use crate::lines::Lines;
use crate::memory::{
    Air, Caps, ENGINE_OCTETS, Fragments, Memory, PORT_OCTETS, ProbeParts, ProbePort,
};
use crate::radio::{self, Identity, RadioTimer, TaskTimer};
use crate::role::{self, Engine, Layout, On};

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
}

/// Serve the host's commands for good: the port's parts and the engine's memory in their places, and
/// over them one installation behind the other, each until the host asks for the next.
pub(crate) async fn serve(
    (around, lines, hart): (&mut Around, &mut Lines, &OnHart<0>),
    memory: Memory,
    waits: &TaskTimer,
) -> ! {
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
        ends,
        key,
        words,
    } = memory;
    let Around {
        wifi_line,
        identity,
        cycles,
        clock,
        work,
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
        (*cycles, *clock, ()),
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
    };
    let ends = Ends::place(ends.lay(), *identity, (net, key), words);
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
        commands = reply.answer(Answer::Reinstalled(Reinstalled::Released { released }));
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
}

/// The host's word for the next installation, to be answered once this one is released.
type Asked<'w> = lent::Owes<'w, 'static, 'static, Command, Answer, RadioNotify>;
/// The radio level's end of the console's questions.
type Work = lent::Asks<'static, 'static, Command, Answer, RadioNotify>;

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
        lines,
    };
    let timer = RadioTimer::new(waits, *cycles);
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
    lines: &'a mut Lines,
}

/// The radio's life in one installation: its starts, its stops, the host's commands in between, and
/// the release, which the host asks of a stopped radio.
async fn live<'id, 'w>(
    radio: &mut Radio<'_, '_, '_, '_, 'id>,
    (mut stopped, mut right): (RadioStopped<'id>, StopRight<'id>),
    mut commands: &'w mut Work,
    channel: SupportedChannel<Caps>,
    timer: &RadioTimer<'_>,
) -> (Released<'id>, Asked<'w>) {
    let identity = radio.identity;
    loop {
        // At rest: a start is awaited.
        let reply = loop {
            let (command, reply) = lent::next(commands).await;
            match command {
                Command::BringUp(_) => break reply,
                Command::Reinstall(_) => {
                    let retired = radio.retires(stopped, timer).await;
                    let rooms = role::ends(radio.on(timer.now()), retired);
                    return (radio.port.release(rooms, right), reply);
                }
                other => commands = reply.answer(refused(&other, Refusal::NotUp)),
            }
        };
        let began = timer.now();
        let running = match radio.comes_up(stopped, channel, timer).await {
            Ok(run) => run,
            Err(StartFailed {
                stopped: again,
                cause,
            }) => {
                stopped = again;
                commands = reply.answer(Answer::BroughtUp(BroughtUp::Failed(match cause {
                    StartFailure::Radio => Level::Radio,
                    StartFailure::Mac => Level::Mac,
                    StartFailure::Channel => Level::Channel,
                })));
                continue;
            }
        };
        let took = timer.now().saturating_duration_since(began);
        radio.flows(&running, timer.now());
        commands = reply.answer(Answer::BroughtUp(BroughtUp::Up {
            station: identity.station.get().octets(),
            access_point: identity.ap.get().octets(),
            port_octets: count(PORT_OCTETS),
            engine_octets: count(ENGINE_OCTETS),
            start_micros: took.record_micros(),
        }));

        // It runs, until a stop is asked.
        let mut run = OnAir::Runs(running);
        let reply = loop {
            if let Passed::Command = radio.pass(timer, commands.arrived()).await {
                let (command, reply) = lent::next(commands).await;
                let answer = match command {
                    Command::Stop(_) => break reply,
                    Command::BringUp(_) | Command::Reinstall(_) => {
                        refused(&command, Refusal::AlreadyUp)
                    }
                    Command::Join(join) => Answer::Joined(match radio.join(join, timer.now()) {
                        Ok(()) => Joined::Joined,
                        Err(refusal) => Joined::Refused(refusal),
                    }),
                    Command::Renew(renew) => {
                        Answer::Renewed(match radio.renew(renew, timer.now()) {
                            Ok(()) => Renewed::Renewed,
                            Err(refusal) => Renewed::Refused(refusal),
                        })
                    }
                    Command::Listen(asked) => {
                        let now = timer.now();
                        Answer::Listening(match role::listens(radio.on(now), asked.to) {
                            Ok(()) => Listening::Listens,
                            Err(refusal) => Listening::Refused(refusal),
                        })
                    }
                    Command::Agree(asked) => Answer::Agreed(radio.agree(asked.at, timer).await),
                    Command::StartBss(asked) => {
                        Answer::BssStarted(match radio.start_bss(asked, timer.now()) {
                            Ok(()) => BssStarted::Started,
                            Err(refusal) => BssStarted::Refused(refusal),
                        })
                    }
                    Command::HearGroup(asked) => {
                        Answer::GroupHeard(match radio.probe(Some(asked.key), timer).await {
                            Ok(Some(_)) => GroupHeard::Installed,
                            Ok(None) => GroupHeard::Hung,
                            Err(refusal) => GroupHeard::Refused(refusal),
                        })
                    }
                    Command::SendGroup(asked) => {
                        Answer::GroupSent(radio.send_group(asked, timer).await)
                    }
                    Command::Probe(asked) => Answer::Probed(radio.probes(asked, timer).await),
                    Command::Leave(leave) => Answer::Left(radio.leave(leave, timer).await),
                    Command::EndInterface(asked) => {
                        Answer::InterfaceEnded(radio.end_interface(asked, timer).await)
                    }
                    Command::Send(asked) => Answer::Sent(radio.send(&asked, timer).await),
                    Command::Move(asked) => {
                        let (moved, left) = radio.moves(run, asked, timer).await;
                        run = left;
                        Answer::Moved(moved)
                    }
                    Command::MoveUnder(asked) => {
                        let (moved, left) = radio.moves_under(run, asked, timer).await;
                        run = left;
                        Answer::MovedUnder(moved)
                    }
                    Command::SetRate(asked) => {
                        radio.ends.rates.at.set(asked.rate);
                        Answer::RateSet(RateSet::Set)
                    }
                    Command::Relay(asked) => Answer::Relays(match radio.relay(asked.over) {
                        Ok(()) => Relays::Relays,
                        Err(refusal) => Relays::Refused(refusal),
                    }),
                    Command::EndRelay(_) => Answer::Relayed(radio.end_relay(timer).await),
                    Command::End(asked) => {
                        radio.receives(asked.behind, timer).await;
                        Answer::Ending(Ending::Ends)
                    }
                    Command::Take(_) => Answer::Taken(Taken::Taken(radio.taken())),
                    Command::AskLines(_) => Answer::Lines(LinesTaken::Taken(radio.lines.take())),
                };
                commands = reply.answer(answer);
            }
        };

        radio.stops(timer.now());
        stopped = radio.goes_down(run, &mut right, timer).await;
        radio.rests(&stopped, timer.now());
        let last = radio.port.last_run();
        let services = last.record.entries;
        let anomaly = !matches!(last.outcome, KeeperOutcome::Stopped);
        commands = reply.answer(Answer::Stopped(Stopped::Stopped {
            home: radio.is_home().await,
            services,
            anomaly,
        }));
    }
}

/// The radio, up.
enum OnAir<'id> {
    /// It runs: what opens the gate and asks a retune.
    Runs(Running<'id>),
    /// Its retune failed.
    Unmoved(RetuneFailed<'id>),
}

/// The frames of a [`service::Send`] that are not offered yet.
#[derive(Clone, Copy)]
enum Offers {
    /// `left` frames, numbered from `number`: the next is offered at `at`.
    Due { number: u16, left: u16, at: Instant },
    /// Each is offered.
    Done,
}

impl Offers {
    /// Offer what is due at `now`, and what is left then. One that waits still is not made two: the
    /// next is offered behind it.
    fn offer(
        self,
        pace: Pace,
        net: &mut Net,
        to: (Peer<{ role::PEERS }>, WmmUserPriority),
        now: Instant,
    ) -> Self {
        let Self::Due { number, left, at } = self else {
            return self;
        };
        if now < at {
            return self;
        }
        match pace {
            Pace::AtOnce => {
                net.offer(to, number, left);
                Self::Done
            }
            Pace::Every { micros } => {
                let at = now
                    .checked_add(Duration::from_micros(micros.into()))
                    .unwrap_or(now);
                if !net.is_drained(to.0) {
                    return Self::Due { number, left, at };
                }
                net.offer(to, number, 1);
                match left.saturating_sub(1) {
                    0 => Self::Done,
                    left => Self::Due {
                        number: number.wrapping_add(1),
                        left,
                        at,
                    },
                }
            }
        }
    }
}

/// How a wait for chains' ends ended, with what settled.
enum Settling {
    Settled(Settled),
    Hung(Settled),
    NeedsStop(Settled),
}

/// How a pass ended.
enum Passed {
    /// The host asks.
    Command,
    /// The sections that had work ran.
    Turned,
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
        timer: &RadioTimer<'_>,
    ) -> Result<Running<'id>, StartFailed<'id>> {
        let waker = waker().await;
        let mut cx = Context::from_waker(&waker);
        self.ends.rates.begins(ends());
        let mut starting = self.port.start(stopped, channel, timer.now());
        loop {
            starting = match self.port.poll_start(starting, &mut cx, timer.now())? {
                StartPoll::Running(running) => return Ok(running),
                StartPoll::Pending(starting) => starting,
            };
            let _turned = self.pass(timer, pending()).await;
        }
    }

    /// A stop of the port to its end, the pump's passes in between.
    async fn goes_down(
        &mut self,
        run: OnAir<'id>,
        right: &mut StopRight<'id>,
        timer: &RadioTimer<'_>,
    ) -> RadioStopped<'id> {
        let waker = waker().await;
        let mut cx = Context::from_waker(&waker);
        let from = match run {
            OnAir::Runs(running) => StopFrom::Running(running),
            OnAir::Unmoved(failed) => StopFrom::RetuneFailed(failed),
        };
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
        timer: &RadioTimer<'_>,
    ) -> (Moved, OnAir<'id>) {
        let OnAir::Runs(running) = run else {
            return (Moved::Refused(Refusal::NotUp), run);
        };
        let refused = |refusal| Moved::Refused(refusal);
        let Some(to) = Ghz2_4Channel::mhz20(asked.to).ok().and_then(channel) else {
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
            if let Passed::Command = self.pass(timer, timer.wait_until(until)).await {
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
            let _turned = self.pass(timer, pending()).await;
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
    async fn retires(
        &mut self,
        stopped: RadioStopped<'id>,
        timer: &RadioTimer<'_>,
    ) -> Retired<'id> {
        loop {
            let home = poll_fn(|cx| Poll::Ready(self.port.poll_units_home(cx))).await;
            if let Poll::Ready(units) = home {
                return self.port.retire(stopped, units);
            }
            let _turned = self.pass(timer, pending()).await;
        }
    }

    /// Whether every unit and every buffer of the port is home.
    async fn is_home(&mut self) -> bool {
        poll_fn(|cx| Poll::Ready(self.port.poll_units_home(cx).is_ready())).await
    }

    /// One pass of the pump, let go when `asked` ends first.
    async fn pass(&mut self, timer: &RadioTimer<'_>, asked: impl Future<Output = ()>) -> Passed {
        let came = {
            let net = &mut *self.ends.net;
            pinned!(mut came = data::wait(self.engine, self.port, net, self.owed, timer));
            pinned!(mut asked = asked);
            poll_fn(|cx| {
                if asked.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(None);
                }
                let began = crate::ends::clock();
                let came = came.as_mut().poll(cx).map(Some);
                crate::ends::kind(6, began);
                came
            })
            .await
        };
        match came {
            None => Passed::Command,
            Some(came) => {
                self.turn(came, timer);
                Passed::Turned
            }
        }
    }

    /// The sections that have work of what `came`.
    fn turn(&mut self, came: Came, timer: &RadioTimer<'_>) {
        self.ends.net.received.needs_stop |= came.port.needs_stop.is_raised();
        self.ends.rates.section(ends());
        let mut turn = self.ends.turn(self.port, timer.now());
        let at = match (came.port.tx.is_raised(), came.port.rx.is_raised()) {
            (true, false) => 0,
            (false, true) => 1,
            (true, true) => 2,
            (false, false) if came.network.sends.is_raised() => 3,
            (false, false) => 4,
        };
        let began = crate::ends::clock();
        self.owed = data::turn(self.engine, self.owed, came, &mut turn);
        crate::ends::kind(at, began);
        let began = crate::ends::clock();
        self.lines.pass(ends());
        crate::ends::kind(5, began);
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
        self.ends.net.withdraw();
        if let Some(owed) = role::stops(self.on(now)) {
            self.owed = owed;
        }
    }

    /// The radio stopped: the data's places rest, and the counts begin anew.
    fn rests(&mut self, stopped: &RadioStopped<'id>, now: Instant) {
        role::rests(self.on(now), stopped);
        role::end_bss(self.on(now));
        self.ends.net.received = Received::default();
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
        timer: &RadioTimer<'_>,
    ) -> Result<Option<FrameEnd>, Refusal> {
        let until = timer.now().checked_add(BOUND).ok_or(Refusal::StepFailed)?;
        let own = self.identity.station.get().octets();
        let before = ends();
        let owed = role::probe(self.on(timer.now()), own, key)?;
        self.owed = self.owed.and(owed);
        loop {
            let (owed, end) = role::probed(self.on(timer.now()));
            self.owed = self.owed.and(owed);
            if end.is_some() {
                self.ends.rates.apart(ends().wrapping_sub(before));
                return Ok(end);
            }
            if let Passed::Command = self.pass(timer, timer.wait_until(until)).await {
                return Ok(None);
            }
        }
    }

    /// Send the Probe Requests of `asked`, each behind the time that the last one's answer has: an
    /// access point answers one at a time.
    async fn probes(&mut self, asked: service::Probe, timer: &RadioTimer<'_>) -> Probed {
        if !(1..=service::MOST_FRAMES).contains(&asked.frames) {
            return Probed::Refused(Refusal::Frames);
        }
        let mut sent = 0_u16;
        for _ in 0..asked.frames {
            match self.probe(None, timer).await {
                Ok(Some(FrameEnd::Delivered)) => sent = sent.saturating_add(1),
                Ok(Some(FrameEnd::NotAcknowledged | FrameEnd::NotSent(_))) => {}
                Ok(None) => break,
                Err(refusal) => return Probed::Refused(refusal),
            }
            let Some(until) = timer.now().checked_add(BETWEEN_PROBES) else {
                break;
            };
            while timer.now() < until {
                let _passed = self.pass(timer, timer.wait_until(until)).await;
            }
        }
        Probed::Sent(sent)
    }

    /// Send the frames of `asked` to the group and wait until none is left. Nobody acknowledges
    /// them, and no rate controller learns of one.
    async fn send_group(&mut self, asked: service::SendGroup, timer: &RadioTimer<'_>) -> GroupSent {
        if !(1..=service::MOST_FRAMES).contains(&asked.frames) {
            return GroupSent::Refused(Refusal::Frames);
        }
        let Some(group) = self.ends.net.group() else {
            return GroupSent::Refused(Refusal::NoGroup);
        };
        let Some(until) = timer.now().checked_add(BOUND) else {
            return GroupSent::Refused(Refusal::StepFailed);
        };
        let before = ends();
        self.ends
            .net
            .offer((group, PRIORITY), asked.first, asked.frames);
        let queue = QueueId::new(group, PRIORITY).list();
        loop {
            let passed = self.pass(timer, timer.wait_until(until)).await;
            let now = self.port.queue(queue);
            if self.ends.net.is_drained(group) && now.laid.get() == 0 && now.lent.get() == 0 {
                let ends = ends().wrapping_sub(before);
                self.ends.rates.apart(ends);
                return GroupSent::Sent {
                    ends: u16::try_from(ends).unwrap_or(u16::MAX),
                };
            }
            if let Passed::Command = passed {
                self.ends.net.withdraw();
                return GroupSent::Hung;
            }
        }
    }

    /// Ask peer `at` for an agreement, and begin it as the peer grants it.
    async fn agree(&mut self, at: u8, timer: &RadioTimer<'_>) -> Agreed {
        match self.agrees(at, timer).await {
            Ok(agreed) => agreed,
            Err(refusal) => Agreed::Refused(refusal),
        }
    }

    async fn agrees(&mut self, at: u8, timer: &RadioTimer<'_>) -> Result<Agreed, Refusal> {
        let until = timer.now().checked_add(BOUND).ok_or(Refusal::StepFailed)?;
        let own = role::own(&self.identity, at).get().octets();
        let peer = self
            .ends
            .net
            .address(role::numbered(at)?)
            .ok_or(Refusal::NotLinked)?;
        let before = ends();
        let owed = role::names(self.on(timer.now()), at)?;
        self.owed = self.owed.and(owed);
        let first = loop {
            if let Some(first) = role::next(self.on(timer.now()), at)? {
                break first;
            }
            if let Passed::Command = self.pass(timer, timer.wait_until(until)).await {
                return Ok(Agreed::Hung);
            }
        };
        self.ends.told.granted = Granted::Waits;
        let owed = role::asks(self.on(timer.now()), at, (own, peer), first)?;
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
            if let Passed::Command = self.pass(timer, timer.wait_until(until)).await {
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

    /// Put another key in the place of a peer's.
    fn renew(&mut self, renew: Renew, now: Instant) -> Result<(), Refusal> {
        let owed = role::renew(self.on(now), renew)?;
        self.owed = self.owed.and(owed);
        Ok(())
    }

    /// Send the frames of `asked` and wait for their ends.
    async fn send(&mut self, asked: &service::Send, timer: &RadioTimer<'_>) -> Sent {
        match self.settling(asked, asked.frames, timer).await {
            Ok(Settling::Settled(settled)) => Sent::Sent(settled),
            Ok(Settling::Hung(settled)) => Sent::Hung(settled),
            Ok(Settling::NeedsStop(settled)) => Sent::NeedsStop(settled),
            Err(refusal) => Sent::Refused(refusal),
        }
    }

    /// Forward the frames of the first two peers to each other.
    fn relay(&mut self, over: Queues) -> Result<(), Refusal> {
        for at in 0..2 {
            let peer = role::numbered(at)?;
            self.ends.net.address(peer).ok_or(Refusal::NotLinked)?;
        }
        self.ends.rates.settled.set(Settled::default());
        self.ends.losses.lost = 0;
        self.ends.rates.attempts.set(match over {
            Queues::One => NonZeroU8::MIN,
            Queues::Two => const { NonZeroU8::new(service::ATTEMPTS).unwrap() },
        });
        self.ends.net.relay(over);
        Ok(())
    }

    /// Wait until what came was forwarded and settled.
    async fn end_relay(&mut self, timer: &RadioTimer<'_>) -> Relayed {
        if !self.ends.net.relays() {
            return Relayed::Refused(Refusal::NotLinked);
        }
        let Some(until) = timer.now().checked_add(BOUND) else {
            return Relayed::Refused(Refusal::StepFailed);
        };
        loop {
            let idle = (0..2).filter_map(|at| role::numbered(at).ok()).all(|peer| {
                let queue = QueueId::new(peer, self.ends.net.priority(peer));
                let now = self.port.queue(queue.list());
                now.laid.get() == 0 && now.lent.get() == 0
            });
            if idle && let Some(of) = self.ends.net.relayed() {
                self.ends.rates.attempts.set(NonZeroU8::MIN);
                return Relayed::Ended {
                    of,
                    settled: Settled {
                        lost: self.ends.losses.lost,
                        ..self.ends.rates.settled.get()
                    },
                };
            }
            if let Passed::Command = self.pass(timer, timer.wait_until(until)).await {
                self.ends.net.withdraw();
                return Relayed::Hung;
            }
        }
    }

    /// End a peer's link while a chain of the frames asked for is on the air, and the receive rule
    /// with the last of them. The peer's key leaves once that chain has ended.
    async fn leave(&mut self, leave: Leave, timer: &RadioTimer<'_>) -> Left {
        let asked = service::Send {
            to: leave.at,
            first: leave.first,
            frames: leave.frames,
            pace: Pace::AtOnce,
            category: service::Category::BestEffort,
        };
        // Behind the pass in which a chain settled the next one is out.
        let settled = match self.settling(&asked, leave.frames / 2, timer).await {
            Ok(Settling::Settled(settled)) => settled,
            Ok(Settling::Hung(settled)) => return Left::Hung(settled),
            Ok(Settling::NeedsStop(settled)) => return Left::NeedsStop(settled),
            Err(refusal) => return Left::Refused(refusal),
        };
        match self.unlink(leave.at, timer.now()) {
            Ok(on_the_air) => Left::Left {
                settled,
                on_the_air,
            },
            Err(refusal) => Left::Refused(refusal),
        }
    }

    /// End one interface while frames go to a peer of the other.
    async fn end_interface(
        &mut self,
        asked: service::EndInterface,
        timer: &RadioTimer<'_>,
    ) -> InterfaceEnded {
        match self.ends_interface(&asked, timer).await {
            Ok(Some((settled, took))) => InterfaceEnded::Ended {
                settled,
                micros: u32::try_from(took.as_micros()).unwrap_or(u32::MAX),
            },
            Ok(None) => InterfaceEnded::Hung,
            Err(refusal) => InterfaceEnded::Refused(refusal),
        }
    }

    /// The chains of the other's frames and the time that the end took; `None`: not within the bound.
    async fn ends_interface(
        &mut self,
        asked: &service::EndInterface,
        timer: &RadioTimer<'_>,
    ) -> Result<Option<(Settled, Duration)>, Refusal> {
        let beside = service::Send {
            to: asked.beside,
            first: asked.first,
            frames: asked.frames,
            pace: Pace::AtOnce,
            category: service::Category::BestEffort,
        };
        // Behind the pass in which a chain settled the next one is out.
        let Settling::Settled(_) = self.settling(&beside, asked.frames / 2, timer).await? else {
            return Ok(None);
        };
        let began = timer.now();
        let until = began.checked_add(BOUND).ok_or(Refusal::StepFailed)?;
        let owed = role::ends_interface(self.on(began), asked.of)?;
        self.owed = self.owed.and(owed);
        let took = loop {
            let (owed, now) = role::interface_now(self.on(timer.now()), asked.of);
            self.owed = self.owed.and(owed);
            if now == role::InterfaceNow::Ended {
                break timer.now().saturating_duration_since(began);
            }
            if let Passed::Command = self.pass(timer, timer.wait_until(until)).await {
                self.ends.net.withdraw();
                return Ok(None);
            }
        };
        let settled = self.settled(asked.frames, timer).await;
        Ok(settled.map(|settled| (settled, took)))
    }

    /// The radio away and back in each round while half of its frames are to go.
    async fn moves_under(
        &mut self,
        mut run: OnAir<'id>,
        asked: service::MoveUnder,
        timer: &RadioTimer<'_>,
    ) -> (MovedUnder, OnAir<'id>) {
        let mut all = Settled::default();
        let mut longest = 0;
        for round in 0..u16::from(asked.rounds) {
            let send = service::Send {
                to: asked.to,
                first: asked.first.wrapping_add(round.wrapping_mul(asked.frames)),
                frames: asked.frames,
                pace: Pace::AtOnce,
                category: service::Category::BestEffort,
            };
            match self.settling(&send, asked.frames / 2, timer).await {
                Ok(Settling::Settled(_)) => {}
                Ok(Settling::Hung(_) | Settling::NeedsStop(_)) => return (MovedUnder::Hung, run),
                Err(refusal) => return (MovedUnder::Refused(refusal), run),
            }
            for (to, stay) in [(asked.away, Stay::Away), (asked.home, Stay::Back)] {
                let (moved, left) = self.moves(run, service::Move { to, stay }, timer).await;
                run = left;
                match (moved, stay) {
                    (Moved::Moved { shut_micros, .. }, Stay::Away) => {
                        longest = shut_micros.max(longest);
                    }
                    (Moved::Moved { .. }, Stay::Home | Stay::Back) => {}
                    (Moved::Refused(refusal), _) => return (MovedUnder::Refused(refusal), run),
                    (Moved::Hung | Moved::Failed, _) => return (MovedUnder::Hung, run),
                }
            }
            match self.settled(asked.frames, timer).await {
                Some(settled) => all = sum(&all, &settled),
                None => return (MovedUnder::Hung, run),
            }
        }
        let moved = MovedUnder::Moved {
            settled: all,
            shut_micros: longest,
            taken_back: self.taken_back(),
        };
        (moved, run)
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

    /// Pass until `chains` settled since the last [`Self::settling`] began; `None`: not within the
    /// bound.
    async fn settled(&mut self, chains: u16, timer: &RadioTimer<'_>) -> Option<Settled> {
        let until = timer.now().checked_add(BOUND)?;
        loop {
            let settled = Settled {
                lost: self.ends.losses.lost,
                ..self.ends.rates.settled.get()
            };
            if settled.by_interrupt.saturating_add(settled.otherwise) >= chains {
                return Some(settled);
            }
            if timer.now() >= until {
                self.ends.net.withdraw();
                return None;
            }
            let _passed = self.pass(timer, timer.wait_until(until)).await;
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

    /// Offer the frames of `asked` and wait for the ends of `chains` of them.
    async fn settling(
        &mut self,
        asked: &service::Send,
        chains: u16,
        timer: &RadioTimer<'_>,
    ) -> Result<Settling, Refusal> {
        if !(1..=service::MOST_FRAMES).contains(&asked.frames) {
            return Err(Refusal::Frames);
        }
        let peer = role::numbered(asked.to)?;
        if self.ends.net.address(peer).is_none() {
            return Err(Refusal::NotLinked);
        }
        let until = timer.now().checked_add(BOUND).ok_or(Refusal::StepFailed)?;
        self.ends.rates.settled.set(Settled::default());
        self.ends.losses.lost = 0;
        let to = (peer, priority_of(asked.category));
        let mut offers = Offers::Due {
            number: asked.first,
            left: asked.frames,
            at: timer.now(),
        };
        loop {
            offers = offers.offer(asked.pace, self.ends.net, to, timer.now());
            let next = match offers {
                Offers::Due { at, .. } => at.min(until),
                Offers::Done => until,
            };
            let passed = self.pass(timer, timer.wait_until(next)).await;
            let settled = Settled {
                lost: self.ends.losses.lost,
                ..self.ends.rates.settled.get()
            };
            if self.ends.net.received.needs_stop {
                return Ok(Settling::NeedsStop(settled));
            }
            if ended(&settled) >= chains {
                return Ok(Settling::Settled(settled));
            }
            if let Passed::Command = passed
                && timer.now() >= until
            {
                self.ends.net.withdraw();
                return Ok(Settling::Hung(settled));
            }
        }
    }

    /// Pass until `frames` whole frames more came.
    async fn receives(&mut self, frames: u16, timer: &RadioTimer<'_>) {
        let whole = |received: &Received| {
            received
                .from
                .iter()
                .fold(0_u16, |sum, of| sum.saturating_add(of.whole))
        };
        self.ends.net.received = Received::default();
        while whole(&self.ends.net.received) < frames {
            let _turned = self.pass(timer, pending()).await;
        }
    }

    /// What was received since this was asked last.
    fn taken(&mut self) -> Received {
        let before = self.refusals;
        let now = role::refusals(self.engine).unwrap_or(before);
        self.refusals = now;
        let received = core::mem::take(&mut self.ends.net.received);
        let probe_responses = core::mem::take(&mut self.ends.told.probe_responses);
        let beacons = core::mem::take(&mut self.ends.told.beacons);
        let mut beacons = beacons;
        for (to, of) in beacons
            .late_by
            .iter_mut()
            .zip(crate::ends::KINDS.iter().flatten().take(12).enumerate())
        {
            let (at, of) = of;
            let of = of.swap(0, core::sync::atomic::Ordering::SeqCst);
            // Hundredths of a millisecond would not fit: tenths.
            let of = if at % 2 == 0 { of / 32_000 } else { of };
            *to = u16::try_from(of).unwrap_or(u16::MAX);
        }
        beacons.late_sum =
            crate::ends::KINDS[6][0].swap(0, core::sync::atomic::Ordering::SeqCst) / 320;
        Received {
            probe_responses,
            beacons,
            taken_back: self.taken_back(),
            earlier_key: now.earlier_key.saturating_sub(before.earlier_key),
            refused: others(&now).saturating_sub(others(&before)),
            ..received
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
        no_room_at_once,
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
        no_room_at_once,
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

/// A count or a size of this chip.
fn count(size: usize) -> u32 {
    u32::try_from(size).unwrap_or(u32::MAX)
}

/// The radio's start failed at a step: every command is refused until the next boot.
async fn failed(mut commands: &mut Work) -> ! {
    loop {
        let (command, reply) = lent::next(commands).await;
        commands = reply.answer(refused(&command, Refusal::StepFailed));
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

/// Two counts as one.
const fn sum(one: &Settled, other: &Settled) -> Settled {
    Settled {
        by_interrupt: one.by_interrupt.saturating_add(other.by_interrupt),
        otherwise: one.otherwise.saturating_add(other.otherwise),
        acknowledged: one.acknowledged.saturating_add(other.acknowledged),
        unanswered: one.unanswered.saturating_add(other.unanswered),
        collided: one.collided.saturating_add(other.collided),
        withdrawn: one.withdrawn.saturating_add(other.withdrawn),
        lost: one.lost.saturating_add(other.lost),
        aggregates: one.aggregates.saturating_add(other.aggregates),
        longest: if one.longest > other.longest {
            one.longest
        } else {
            other.longest
        },
    }
}

/// `command`'s answer that nothing was done for `refusal`.
const fn refused(command: &Command, refusal: Refusal) -> Answer {
    match command {
        Command::BringUp(_) => Answer::BroughtUp(BroughtUp::Refused(refusal)),
        Command::Join(_) => Answer::Joined(Joined::Refused(refusal)),
        Command::Listen(_) => Answer::Listening(Listening::Refused(refusal)),
        Command::Agree(_) => Answer::Agreed(Agreed::Refused(refusal)),
        Command::Renew(_) => Answer::Renewed(Renewed::Refused(refusal)),
        Command::StartBss(_) => Answer::BssStarted(BssStarted::Refused(refusal)),
        Command::HearGroup(_) => Answer::GroupHeard(GroupHeard::Refused(refusal)),
        Command::SendGroup(_) => Answer::GroupSent(GroupSent::Refused(refusal)),
        Command::Probe(_) => Answer::Probed(Probed::Refused(refusal)),
        Command::Leave(_) => Answer::Left(Left::Refused(refusal)),
        Command::EndInterface(_) => Answer::InterfaceEnded(InterfaceEnded::Refused(refusal)),
        Command::Send(_) => Answer::Sent(Sent::Refused(refusal)),
        Command::SetRate(_) => Answer::RateSet(RateSet::Refused(refusal)),
        Command::Relay(_) => Answer::Relays(Relays::Refused(refusal)),
        Command::EndRelay(_) => Answer::Relayed(Relayed::Refused(refusal)),
        Command::Take(_) => Answer::Taken(Taken::Refused(refusal)),
        Command::AskLines(_) => Answer::Lines(LinesTaken::Refused(refusal)),
        Command::Stop(_) => Answer::Stopped(Stopped::Refused(refusal)),
        Command::Move(_) => Answer::Moved(Moved::Refused(refusal)),
        Command::MoveUnder(_) => Answer::MovedUnder(MovedUnder::Refused(refusal)),
        Command::Reinstall(_) => Answer::Reinstalled(Reinstalled::Refused(refusal)),
        Command::End(_) => Answer::Ending(Ending::Refused(refusal)),
    }
}
