//! The engine over the port on the radio's level, for the program's life: both built once where
//! they stay, started and stopped as the host asks, the port by the pair's stand-in, and driven by
//! the runtime's pump in between.

use core::{future::poll_fn, mem::MaybeUninit, pin::pin, task::Poll};

use oer_hil_services_wifi_port::{
    self as service, Agree, Agreement, BroughtUp, BssStarted, Command, Ending, GroupHeard,
    GroupSent, Join, Joined, Leave, Left, Pace, Probed, RateSet, Received, Refusal, Relayed,
    Relays, Renew, Renewed, Sent, Settled, Stopped, Taken,
};
use oer_ip_espressif_wifi_mac_block::TxPowerTable;
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_placement::{Ground, Occupied};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::TxPort as _;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Install, PhyRate, PortPools, PortRates as _, StopFrom, Stopped as RadioStopped, TransmitGate,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    Agreed, EmptyKeyRoom, FrameEnd, Peer, Rest as Owed, RxRefusals,
};
use oer_protocols_ieee80211_core_datapath::queues::QueueId;
use oer_protocols_ieee80211_core_upper_mac::block_ack::{
    TxBlockAckConfig, TxBlockAckResponse, TxBlockAckSession,
};
use oer_protocols_ieee80211_runtime::data::{self, Came};
use oer_protocols_ieee80211_wire::block_ack::frame::{AmsduSupport, BlockAckWindow};
use oer_protocols_ieee80211_wire::phy::{
    HtGuardInterval, HtMcs, HtRate, LegacyRate, PpduBandwidth,
};
use oer_protocols_ieee80211_wire::tsf::TimeUnits;
use oer_protocols_radio_contracts_installation::Mint;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    HalRing, KeeperOutcome, MacSeen, Masked,
    life::Rights,
    link::StopNeeded,
    wifi::{Begun, TxSide},
};
use oer_soc_espressif_esp32s31_hal::{
    radio::ieee80211::{
        dma::{receive::RxRing, transmit::TxInstallation},
        init::query_tx_power_table,
    },
    system::{cycles::CycleCounter, owner::MacPowerInterruptRegisters},
};
use oer_soc_espressif_family_interrupt_table::Line;

use crate::ends::{Ends, Losses, Net, PRIORITY, PortsRates, Said};
use crate::image::{Answer, RadioNotify, ends};
use crate::memory::{
    Air, ENGINE_OCTETS, LONG_OCTETS, Memory, PLACE, ProbePort, RING, Rest, RxParts, TxParts, Words,
};
use crate::radio::{Cold, Identity, Questions, RadioTimer, TaskTimer, Work, begin};
use crate::role::{self, Engine, Layout, On};

/// The bound of one [`service::Send`], far above the time of its frames.
const BOUND: Duration = Duration::from_secs(5);
/// [`service::Rate::HtMcs7`].
const HT: Option<HtRate> = match HtMcs::new(7) {
    Some(mcs) => HtRate::new(mcs, PpduBandwidth::Mhz20, HtGuardInterval::Normal),
    None => None,
};
/// The time that an access point has to answer a request for an agreement.
const ANSWERS: Duration = Duration::from_millis(200);
/// The time that a Probe Request leaves to its answer, above the answer's own.
const BETWEEN_PROBES: Duration = Duration::from_millis(10);

/// What the port's task is lent for the program's life, beside its memory.
pub(crate) struct Around {
    /// The right to the MAC's handler.
    pub(crate) wifi_line: Line<crate::image::WifiIrq>,
    pub(crate) power_irq: MacPowerInterruptRegisters,
    pub(crate) identity: Identity,
    pub(crate) cycles: CycleCounter,
    /// The clock of the timer that `serve` waits on, by which the port says when a TSF was zero.
    pub(crate) clock: crate::LevelClock,
    pub(crate) questions: Questions<RadioNotify, ()>,
    pub(crate) work: Work<Command, Answer, RadioNotify>,
}

/// Serve the host's commands over the port of the installation that `mint` makes, for good: the
/// transmit half's places, then the port over them.
pub(crate) async fn serve<'id>(
    mint: Mint<'id, PortPools<Layout>>,
    (around, hart): (&mut Around, &OnHart<0>),
    memory: Memory,
    waits: &TaskTimer,
) -> ! {
    let Memory {
        seen,
        session,
        rest,
        rx,
        book,
        table,
        arena,
        powers,
        ground,
        net,
        key,
        words,
    } = memory;
    let mut installation = MaybeUninit::uninit();
    let installation = TxInstallation::claim(&mut installation, arena, table);
    let mut air = MaybeUninit::uninit();
    let tx = TxSide {
        book,
        installation,
        air: Air::build(&mut air),
    };
    pin!(over(
        mint,
        (tx, rx),
        (seen, session),
        (around, hart),
        Start {
            rest,
            powers,
            ground,
            net,
            key,
            words,
        },
        waits
    ))
    .await
}

/// The memory of a start, and the engine's.
struct Start {
    rest: Occupied<'static, Rest>,
    powers: &'static mut MaybeUninit<TxPowerTable>,
    ground: &'static mut Ground<ENGINE_OCTETS>,
    net: &'static mut MaybeUninit<Net>,
    key: EmptyKeyRoom,
    words: Words,
}

/// The port in its place over both `sides`, and the engine in its room.
async fn over<'id>(
    mint: Mint<'id, PortPools<Layout>>,
    sides: (TxParts<'_, 'id>, RxParts),
    told: (MacSeen, StopNeeded),
    (around, hart): (&mut Around, &OnHart<0>),
    start: Start,
    waits: &TaskTimer,
) -> ! {
    let Install {
        key,
        stopped,
        right: _right,
        data,
        gate,
    } = mint.into_pools();
    let Start {
        rest,
        powers,
        ground,
        net,
        key: key_room,
        words,
    } = start;
    let mut port = MaybeUninit::uninit();
    let mut port = ProbePort::build(
        &mut port,
        Rights::new(key),
        sides,
        told,
        (around.cycles, around.clock, ()),
        crate::channel::CHANNEL.into(),
    );
    pin!(engine_over(
        &mut port,
        (data, gate, stopped),
        (ground, (net, key_room), words),
        (around, hart),
        (rest, powers),
        waits
    ))
    .await
}

/// The engine in its room over the `port` that stays in its place.
async fn engine_over<'e, 'id>(
    port: &mut ProbePort<'e, '_, 'id>,
    (data, gate, stopped): (role::Rights<'id>, TransmitGate<'id>, RadioStopped<'id>),
    (ground, rooms, words): (
        &'static mut Ground<ENGINE_OCTETS>,
        (&'static mut MaybeUninit<Net>, EmptyKeyRoom),
        Words,
    ),
    (around, hart): (&'e mut Around, &'e OnHart<0>),
    start: (
        Occupied<'static, Rest>,
        &'static mut MaybeUninit<TxPowerTable>,
    ),
    waits: &TaskTimer,
) -> ! {
    let ofdm = port.rate(PhyRate::Legacy(LegacyRate::Ofdm24M));
    let ht = HT.and_then(|rate| port.rate(PhyRate::Ht(rate)));
    let aggregate = ht.and_then(|rate| port.ampdu_rate(rate));
    let (Some(ofdm), Some(ht), Some(aggregate)) = (ofdm, ht, aggregate) else {
        // The channel carries both, and the port aggregates at the second.
        failed(&mut around.work).await
    };
    let Some(mut engine) = role::place(ground.lay(), &around.identity, data, gate) else {
        // The factory's addresses are two stations'.
        failed(&mut around.work).await
    };
    let mut radio = Radio {
        port,
        engine: &mut engine,
        ends: Ends::new(
            around.identity,
            PortsRates {
                ofdm,
                ht,
                aggregate,
            },
            rooms,
            words,
        ),
        identity: around.identity,
        owed: Owed::Event,
        refusals: RxRefusals::default(),
    };
    pin!(live(&mut radio, stopped, (around, hart), start, waits)).await
}

/// The port and the engine, each in its place, and what is lent to a section.
struct Radio<'a, 'r, 'e, 'p, 'id> {
    port: &'a mut ProbePort<'e, 'p, 'id>,
    engine: &'a mut Engine<'r, 'e, 'p, 'id>,
    ends: Ends<'id>,
    identity: Identity,
    /// Whether the engine's intake owes a round.
    owed: Owed,
    /// The engine's refusals as they were taken last.
    refusals: RxRefusals,
}

/// The radio's life: its starts, its stops, and the host's commands in between.
async fn live<'r, 'e, 'id>(
    radio: &mut Radio<'_, 'r, 'e, '_, 'id>,
    mut stopped: RadioStopped<'id>,
    (around, hart): (&'e mut Around, &'e OnHart<0>),
    (mut rest, powers): (
        Occupied<'static, Rest>,
        &'static mut MaybeUninit<TxPowerTable>,
    ),
    waits: &TaskTimer,
) -> ! {
    let Around {
        wifi_line,
        power_irq,
        identity,
        cycles,
        clock: _,
        questions,
        work: commands,
    } = around;
    let (identity, cycles) = (*identity, *cycles);
    let timer = RadioTimer::new(waits, cycles);
    let mut line = wifi_line.closed(hart);
    let mut power = Masked::take(power_irq);
    let mut commands = commands;
    // The cold start's inputs, and the powers of them, which hold for the program's life.
    let Ok(mut cold) = Cold::of(identity) else {
        failed(commands).await
    };
    let powers = &*powers.write(query_tx_power_table(&mut cold.sources));
    loop {
        // At rest: a start is awaited.
        let reply = loop {
            let (command, reply) = commands.next().await;
            match command {
                Command::BringUp(_) => break reply,
                other => commands = reply.answer(refused(&other, Refusal::NotUp)),
            }
        };
        let starting = radio.port.begin(stopped);
        let (prepared, waits) = match questions
            .prepared(&mut rest.ring.walker, &mut cold, &timer, |_mac| {})
            .await
        {
            Ok((prepared, waits)) => (prepared, waits),
            Err((phase, index)) => {
                let commands = reply.answer(Answer::BroughtUp(BroughtUp::Failed { phase, index }));
                failed(commands).await
            }
        };
        let (Rest { ring, place, at }, rest_place) = rest.vacate();
        let (mac, ring, walker) =
            begin::<_, PLACE, RING, LONG_OCTETS, _>(prepared, |open| open, power, place, ring);
        radio.ends.rates.begins(ends());
        let (running, live) = radio.port.start(
            starting,
            Begun {
                mac,
                ring: (HalRing::new(ring, cycles), walker),
                at,
                line,
                powers,
                channel: crate::channel::CHANNEL.into(),
            },
        );
        radio.flows(&live, timer.now());
        commands = reply.answer(Answer::BroughtUp(BroughtUp::Up {
            station: identity.station,
            access_point: identity.ap,
            port_octets: count(size_of::<ProbePort<'_, '_, '_>>()),
            engine_octets: count(ENGINE_OCTETS),
            lent_micros: waits.lent,
            channel_micros: waits.channel,
        }));

        // It runs, until a stop is asked.
        let reply = loop {
            if let Passed::Command = radio.pass(&timer, commands.arrived()).await {
                let (command, reply) = commands.next().await;
                let answer = match command {
                    Command::Stop(_) => break reply,
                    Command::BringUp(_) => refused(&command, Refusal::AlreadyUp),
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
                    Command::StartBss(asked) => {
                        Answer::BssStarted(match radio.start_bss(asked, timer.now()) {
                            Ok(()) => BssStarted::Started,
                            Err(refusal) => BssStarted::Refused(refusal),
                        })
                    }
                    Command::HearGroup(asked) => {
                        Answer::GroupHeard(match radio.probe(Some(asked.key), &timer).await {
                            Ok(Some(_)) => GroupHeard::Installed,
                            Ok(None) => GroupHeard::Hung,
                            Err(refusal) => GroupHeard::Refused(refusal),
                        })
                    }
                    Command::SendGroup(asked) => {
                        Answer::GroupSent(radio.send_group(asked, &timer).await)
                    }
                    Command::Probe(asked) => Answer::Probed(radio.probes(asked, &timer).await),
                    Command::Agree(asked) => {
                        Answer::Agreement(match radio.agree(asked, &timer).await {
                            Ok(agreement) => agreement,
                            Err(refusal) => Agreement::Refused(refusal),
                        })
                    }
                    Command::Leave(leave) => Answer::Left(radio.leave(leave, &timer).await),
                    Command::Send(asked) => Answer::Sent(radio.send(&asked, &timer).await),
                    Command::SetRate(asked) => {
                        radio.ends.rates.at = asked.rate;
                        Answer::RateSet(RateSet::Set)
                    }
                    Command::Relay(_) => Answer::Relays(match radio.relay() {
                        Ok(()) => Relays::Relays,
                        Err(refusal) => Relays::Refused(refusal),
                    }),
                    Command::EndRelay(_) => Answer::Relayed(radio.end_relay(&timer).await),
                    Command::End(asked) => {
                        radio.receives(asked.behind, &timer).await;
                        Answer::Ending(Ending::Ends)
                    }
                    Command::Take(_) => Answer::Taken(Taken::Taken(radio.taken())),
                };
                commands = reply.answer(answer);
            }
        };

        radio.stops(timer.now());
        let stopping = radio.port.stop(StopFrom::Running(running));
        let Some(halted) = radio.port.halt().await else {
            // Not a case: the radio was up.
            failed(reply.answer(Answer::Stopped(Stopped::Refused(Refusal::StepFailed)))).await
        };
        let mac = questions.reset.call(halted.mac).await;
        let (ring, place) = RxRing::release(halted.ring.into_ring(), &mac);
        stopped = radio.port.at_reset(stopping, &mac);
        // The parts are in their place before the next wait.
        line = halted.line;
        power = halted.power;
        rest = Occupied::fill(
            rest_place,
            Rest {
                ring,
                place,
                at: halted.at,
            },
        );
        questions.home.call(mac.into()).await;
        radio.rests(&stopped, timer.now());
        commands = reply.answer(Answer::Stopped(Stopped::Stopped {
            home: radio.port.units_home().is_some(),
            services: halted.record.entries,
            anomaly: !matches!(halted.outcome, KeeperOutcome::Stopped),
        }));
    }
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
    fn offer(self, pace: Pace, net: &mut Net, peer: Peer<{ role::PEERS }>, now: Instant) -> Self {
        let Self::Due { number, left, at } = self else {
            return self;
        };
        if now < at {
            return self;
        }
        match pace {
            Pace::AtOnce => {
                net.offer(peer, number, left);
                Self::Done
            }
            Pace::Every { micros } => {
                let at = now
                    .checked_add(Duration::from_micros(micros.into()))
                    .unwrap_or(now);
                if !net.is_drained(peer) {
                    return Self::Due { number, left, at };
                }
                net.offer(peer, number, 1);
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

impl<'r, 'e, 'p, 'id> Radio<'_, 'r, 'e, 'p, 'id> {
    /// One pass of the pump, let go when `asked` ends first.
    async fn pass(&mut self, timer: &RadioTimer<'_>, asked: impl Future<Output = ()>) -> Passed {
        let came = {
            let net = &mut *self.ends.net;
            let mut came = pin!(data::wait(self.engine, self.port, net, self.owed, timer));
            let mut asked = pin!(asked);
            poll_fn(|cx| {
                if asked.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(None);
                }
                came.as_mut().poll(cx).map(Some)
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
        self.owed = data::turn(self.engine, self.owed, came, &mut turn);
        // As a station's controller: the access point has no such agreement, so neither have we.
        if matches!(self.ends.told.said, Said::Torn) {
            self.agrees(Agreed::Nothing, timer.now());
        }
    }

    /// The engine with what a section of the host's is lent.
    const fn on(&mut self, now: Instant) -> On<'_, 'r, 'e, 'p, 'id> {
        On {
            engine: self.engine,
            ends: &mut self.ends,
            port: self.port,
            now,
        }
    }

    /// The radio runs: the data flows, the gate open.
    fn flows(
        &mut self,
        live: &oer_protocols_ieee80211_contracts_lower_mac::LiveRunning<'id>,
        now: Instant,
    ) {
        role::flows(self.engine);
        if let Some(owed) = role::opens(self.on(now), live) {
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
        let own = self.identity.station;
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
    /// them, and the rate policy learns of none.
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
        self.ends.net.offer(group, asked.first, asked.frames);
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

    /// Put another key in the place of a peer's.
    fn renew(&mut self, renew: Renew, now: Instant) -> Result<(), Refusal> {
        let owed = role::renew(self.on(now), renew)?;
        self.owed = self.owed.and(owed);
        Ok(())
    }

    /// The station's TID goes so from now on, and what was said of it is done.
    fn agrees(&mut self, agreed: Agreed, now: Instant) {
        self.ends.told.said = Said::Nothing;
        let owed = role::agrees(self.on(now), PRIORITY, agreed);
        self.owed = self.owed.and(owed);
    }

    /// Ask the access point for an agreement and wait for its answer, as a station's controller.
    async fn agree(&mut self, asked: Agree, timer: &RadioTimer<'_>) -> Result<Agreement, Refusal> {
        let now = timer.now();
        let mut session = TxBlockAckSession::new(TxBlockAckConfig {
            tid: PRIORITY,
            window: BlockAckWindow::new(asked.window).ok_or(Refusal::Window)?,
            timeout: TimeUnits::ZERO,
            negotiation_timeout: ANSWERS,
            amsdu: AmsduSupport::NotSupported,
        })
        .map_err(|_| Refusal::Window)?;
        let request = session.begin(now).map_err(|_| Refusal::StepFailed)?;
        self.ends.told.said = Said::Nothing;
        let before = ends();
        let owed = role::ask(self.on(now), request.ask)?;
        self.owed = self.owed.and(owed);
        let until = timer.wait_until(request.alarm.deadline);
        let mut until = pin!(until);
        let end = loop {
            if let Some(end) = role::asked(self.on(timer.now())) {
                break end;
            }
            // The frame's own time ends it.
            let _turned = self.pass(timer, core::future::pending()).await;
        };
        self.ends.rates.apart(ends().wrapping_sub(before));
        let agreement = loop {
            match (end, self.ends.told.said) {
                (FrameEnd::NotAcknowledged | FrameEnd::NotSent(_), _) => {
                    break Agreement::NotDelivered;
                }
                (FrameEnd::Delivered, Said::Answered(answer)) => {
                    break match session.on_response_action(answer) {
                        Ok(TxBlockAckResponse::Operational(granted)) => Agreement::Granted {
                            window: granted.window.get(),
                        },
                        Ok(TxBlockAckResponse::Rejected(status)) => Agreement::Declined {
                            status: status.value(),
                        },
                        Err(_) => Agreement::Unanswered,
                    };
                }
                (FrameEnd::Delivered, Said::Nothing | Said::Torn) => {}
            }
            if let Passed::Command = self.pass(timer, until.as_mut()).await {
                break Agreement::Unanswered;
            }
        };
        let agreed = match session.operational() {
            Some(granted) => Agreed::Window(granted.window),
            None => Agreed::Nothing,
        };
        self.agrees(agreed, timer.now());
        Ok(agreement)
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
    fn relay(&mut self) -> Result<(), Refusal> {
        for at in 0..2 {
            let peer = role::numbered(at)?;
            self.ends.net.address(peer).ok_or(Refusal::NotLinked)?;
        }
        self.ends.rates.settled = Settled::default();
        self.ends.losses = Losses::default();
        self.ends.net.relay();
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
                let now = self.port.queue(QueueId::new(peer, PRIORITY).list());
                now.laid.get() == 0 && now.lent.get() == 0
            });
            if idle && let Some(of) = self.ends.net.relayed() {
                return Relayed::Ended {
                    of,
                    settled: self.settled(),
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

    /// What settled since the counts began.
    const fn settled(&self) -> Settled {
        self.ends.losses.beside(self.ends.rates.settled)
    }

    /// Offer the frames of `asked` and wait until `frames` of them were acknowledged or lost.
    async fn settling(
        &mut self,
        asked: &service::Send,
        frames: u16,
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
        self.ends.rates.settled = Settled::default();
        self.ends.losses = Losses::default();
        let mut offers = Offers::Due {
            number: asked.first,
            left: asked.frames,
            at: timer.now(),
        };
        loop {
            offers = offers.offer(asked.pace, self.ends.net, peer, timer.now());
            let next = match offers {
                Offers::Due { at, .. } => at.min(until),
                Offers::Done => until,
            };
            let passed = self.pass(timer, timer.wait_until(next)).await;
            let settled = self.settled();
            if self.ends.net.received.needs_stop {
                return Ok(Settling::NeedsStop(settled));
            }
            if settled.acknowledged.saturating_add(settled.lost) >= frames {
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
            let _turned = self.pass(timer, core::future::pending()).await;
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
        let torn = core::mem::take(&mut self.ends.told.torn);
        Received {
            probe_responses,
            beacons,
            torn,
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
async fn failed(mut commands: &mut Work<Command, Answer, RadioNotify>) -> ! {
    loop {
        let (command, reply) = commands.next().await;
        commands = reply.answer(refused(&command, Refusal::StepFailed));
    }
}

/// `command`'s answer that nothing was done for `refusal`.
const fn refused(command: &Command, refusal: Refusal) -> Answer {
    match command {
        Command::BringUp(_) => Answer::BroughtUp(BroughtUp::Refused(refusal)),
        Command::Join(_) => Answer::Joined(Joined::Refused(refusal)),
        Command::Renew(_) => Answer::Renewed(Renewed::Refused(refusal)),
        Command::StartBss(_) => Answer::BssStarted(BssStarted::Refused(refusal)),
        Command::HearGroup(_) => Answer::GroupHeard(GroupHeard::Refused(refusal)),
        Command::SendGroup(_) => Answer::GroupSent(GroupSent::Refused(refusal)),
        Command::Probe(_) => Answer::Probed(Probed::Refused(refusal)),
        Command::Agree(_) => Answer::Agreement(Agreement::Refused(refusal)),
        Command::Leave(_) => Answer::Left(Left::Refused(refusal)),
        Command::Send(_) => Answer::Sent(Sent::Refused(refusal)),
        Command::SetRate(_) => Answer::RateSet(RateSet::Refused(refusal)),
        Command::Relay(_) => Answer::Relays(Relays::Refused(refusal)),
        Command::EndRelay(_) => Answer::Relayed(Relayed::Refused(refusal)),
        Command::Take(_) => Answer::Taken(Taken::Refused(refusal)),
        Command::Stop(_) => Answer::Stopped(Stopped::Refused(refusal)),
        Command::End(_) => Answer::Ending(Ending::Refused(refusal)),
    }
}
