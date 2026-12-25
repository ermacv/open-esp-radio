//! The engine over the port on the radio's level, for the program's life: both built once where
//! they stay, started and stopped as the host asks, the port by the pair's stand-in, and driven by
//! the runtime's pump in between.

use core::{future::poll_fn, mem::MaybeUninit, pin::pin, task::Poll};

use oer_hil_services_wifi_port::{
    self as service, BroughtUp, Command, Join, Joined, Key, Leave, Left, Protection, Received,
    Refusal, Renew, Renewed, Sent, Settled, Stopped, Taken,
};
use oer_ip_espressif_wifi_mac_block::TxPowerTable;
use oer_portable_memory_placement::{Ground, Occupied};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::TxPort as _;
use oer_protocols_ieee80211_contracts_lower_mac::{
    GateNow, Install, InterfaceProtection, PhyRate, PortPools, PortRates as _, StopFrom,
    Stopped as RadioStopped, TransmitGate,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_datapath::engine::{
    DataPlace, EmptyKeyRoom, KeyPlace, KeyRoom, NewKey, PeerPlace, ReceiveRule, Rest as Owed,
    RxRefusals,
};
use oer_protocols_ieee80211_core_datapath::queues::QueueId;
use oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpPacketNumberStep;
use oer_protocols_ieee80211_runtime::data::{self, Came};
use oer_protocols_ieee80211_wire::{phy::LegacyRate, security::Spp};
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
        init::{MAC_STATION_INTERRUPT_MASK, query_tx_power_table},
    },
    system::{
        cycles::CycleCounter,
        owner::{MacInterruptEnable, MacPowerInterruptRegisters},
    },
};

use crate::ends::{Ends, PRIORITY};
use crate::image::{Answer, RadioNotify, ends};
use crate::memory::{
    Air, ENGINE_OCTETS, LONG_OCTETS, Memory, ProbePort, RING, RX_BYTES, Rest, RxParts, TxParts,
};
use crate::radio::{Cold, Identity, Questions, RadioTimer, TaskTimer, Work, begin};
use crate::role::{self, Engine, Flowing, Layout, Name, Part};

/// The bound of one [`service::Send`], far above the time of its frames.
const BOUND: Duration = Duration::from_secs(5);

/// The octets of the scenario's two pairwise keys, which are no secret.
const fn key(key: Key) -> [u8; 16] {
    match key {
        Key::First => [0x31; 16],
        Key::Second => [0x32; 16],
    }
}

/// What the port's task is lent for the program's life, beside its memory.
pub(crate) struct Around {
    pub(crate) mac_irq: MacInterruptEnable,
    pub(crate) power_irq: MacPowerInterruptRegisters,
    pub(crate) identity: Identity,
    pub(crate) cycles: CycleCounter,
    pub(crate) questions: Questions<RadioNotify, ()>,
    pub(crate) work: Work<Command, Answer, RadioNotify>,
}

/// Serve the host's commands over the port of the installation that `mint` makes, for good: the
/// transmit half's places, then the port over them.
pub(crate) async fn serve<'id>(
    mint: Mint<'id, PortPools<Layout>>,
    around: &mut Around,
    memory: Memory,
    waits: &TaskTimer,
) -> ! {
    let Memory {
        seen,
        session,
        rest,
        rx,
        book,
        room,
        powers,
        ground,
        key,
    } = memory;
    let mut installation = MaybeUninit::uninit();
    let installation = TxInstallation::claim(&mut installation, room, |room| {
        book.give(room.buffer(), room);
    });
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
        around,
        Start {
            rest,
            powers,
            ground,
            key,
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
    key: EmptyKeyRoom,
}

/// The port in its place over both `sides`, and the engine in its room.
async fn over<'id>(
    mint: Mint<'id, PortPools<Layout>>,
    sides: (TxParts<'_, 'id>, RxParts),
    told: (MacSeen, StopNeeded),
    around: &mut Around,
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
        key: key_room,
    } = start;
    let mut port = MaybeUninit::uninit();
    let mut port = ProbePort::build(
        &mut port,
        Rights::new(key),
        sides,
        told,
        (around.cycles, ()),
        crate::channel::CHANNEL.into(),
    );
    pin!(engine_over(
        &mut port,
        (data, gate, stopped),
        (ground, key_room),
        around,
        (rest, powers),
        waits
    ))
    .await
}

/// The engine in its room over the `port` that stays in its place.
async fn engine_over<'e, 'id>(
    port: &mut ProbePort<'e, '_, 'id>,
    (data, gate, stopped): (role::Rights<'id>, TransmitGate<'id>, RadioStopped<'id>),
    (ground, key_room): (&'static mut Ground<ENGINE_OCTETS>, EmptyKeyRoom),
    around: &'e mut Around,
    start: (
        Occupied<'static, Rest>,
        &'static mut MaybeUninit<TxPowerTable>,
    ),
    waits: &TaskTimer,
) -> ! {
    let own = role::own(&around.identity);
    let (Some(address), Some(rate)) = (of(own), port.rate(PhyRate::Legacy(LegacyRate::Ofdm24M)))
    else {
        // The factory's address is one station's, and the channel carries the rate.
        failed(&mut around.work).await
    };
    let mut engine = role::place(ground.lay(), address, data, gate);
    let mut radio = Radio {
        port,
        engine: &mut engine,
        ends: Ends::new(own, rate, key_room),
        own: address,
        owed: Owed::Event,
        refusals: RxRefusals::default(),
    };
    pin!(live(&mut radio, stopped, around, start, waits)).await
}

/// The port and the engine, each in its place, and what is lent to a section.
struct Radio<'a, 'r, 'e, 'p, 'id> {
    port: &'a mut ProbePort<'e, 'p, 'id>,
    engine: &'a mut Engine<'r, 'e, 'p, 'id>,
    ends: Ends<'id>,
    own: IndividualAddress,
    /// Whether the engine's intake owes a round.
    owed: Owed,
    /// The engine's refusals as they were taken last.
    refusals: RxRefusals,
}

/// The radio's life: its starts, its stops, and the host's commands in between.
async fn live<'r, 'e, 'id>(
    radio: &mut Radio<'_, 'r, 'e, '_, 'id>,
    mut stopped: RadioStopped<'id>,
    around: &'e mut Around,
    (mut rest, powers): (
        Occupied<'static, Rest>,
        &'static mut MaybeUninit<TxPowerTable>,
    ),
    waits: &TaskTimer,
) -> ! {
    let Around {
        mac_irq,
        power_irq,
        identity,
        cycles,
        questions,
        work: commands,
    } = around;
    let (identity, cycles) = (*identity, *cycles);
    let timer = RadioTimer::new(waits, cycles);
    let mut bank = Masked::take(mac_irq);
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
            begin::<_, RX_BYTES, RING, LONG_OCTETS, _>(prepared, |open| open, power, place, ring);
        radio.ends.rates.begins(ends());
        let (running, live) = radio.port.start(
            starting,
            Begun {
                mac,
                ring: (HalRing::new(ring, cycles), walker),
                at,
                bank: (bank, MAC_STATION_INTERRUPT_MASK),
                powers,
                channel: crate::channel::CHANNEL.into(),
            },
        );
        radio.flows(&live, timer.now());
        commands = reply.answer(Answer::BroughtUp(BroughtUp::Up {
            address: role::own(&identity),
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
                    Command::Leave(leave) => Answer::Left(radio.leave(leave, &timer).await),
                    Command::Send(asked) => Answer::Sent(radio.send(&asked, &timer).await),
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
        bank = halted.bank;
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
        radio.rests(&stopped);
        commands = reply.answer(Answer::Stopped(Stopped::Stopped {
            home: radio.port.units_home().is_some(),
            services: halted.record.entries,
            anomaly: !matches!(halted.outcome, KeeperOutcome::Stopped),
        }));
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
            let Ends { net, .. } = &mut self.ends;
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
    }

    /// The data as it flows, with what a section is lent.
    fn flowing(
        &mut self,
    ) -> Option<(
        Flowing<'_, 'r, 'e, 'p, 'id>,
        &mut Ends<'id>,
        &mut ProbePort<'e, 'p, 'id>,
    )> {
        match self.engine.data::<Part<'r, 'e, 'p, 'id>>() {
            DataPlace::Flowing(data) => Some((data, &mut self.ends, self.port)),
            DataPlace::Rested(_) | DataPlace::Stopped(_) => None,
        }
    }

    /// The radio runs: the data flows, the gate open.
    fn flows(
        &mut self,
        live: &oer_protocols_ieee80211_contracts_lower_mac::LiveRunning<'id>,
        now: Instant,
    ) {
        if let DataPlace::Rested(rested) = self.engine.data::<Part<'r, 'e, 'p, 'id>>() {
            let mut data = rested.flows();
            let ((), owed) = data.gate(&mut self.ends.turn(self.port, now), |gate, port| {
                if let GateNow::Shut(shut) = gate {
                    let _open = shut.open(port, live);
                }
            });
            self.owed = owed;
        }
    }

    /// The data stops, before the radio does.
    fn stops(&mut self, now: Instant) {
        self.ends.net.withdraw();
        if let Some((data, ends, port)) = self.flowing() {
            self.owed = data.stop(&mut ends.turn(port, now));
        }
    }

    /// The radio stopped: the data's places rest, and the counts begin anew.
    fn rests(&mut self, stopped: &RadioStopped<'id>) {
        if let DataPlace::Stopped(data) = self.engine.data::<Part<'r, 'e, 'p, 'id>>() {
            data.rest(stopped, self.port, &mut self.ends.losses);
        }
        self.ends.net.received = Received::default();
        self.owed = Owed::Event;
    }

    /// Link a peer, its key written when it has one.
    fn join(&mut self, join: Join, now: Instant) -> Result<(), Refusal> {
        let peer = of(join.peer).ok_or(Refusal::Address)?;
        let name = named(join.at)?;
        let own = self.own;
        let (mut data, ends, port) = self.flowing().ok_or(Refusal::NotUp)?;
        if let ReceiveRule::Off(off) = data.rule() {
            let rule = role::rule(peer).ok_or(Refusal::StepFailed)?;
            let protection = match join.protection {
                Protection::Open => InterfaceProtection::Open,
                Protection::Sealed(_) => InterfaceProtection::Ccmp128(Spp::NotNegotiated),
            };
            off.set(&rule, protection, port);
        }
        let PeerPlace::Free(free) = role::peer(&mut data, name) else {
            return Err(Refusal::Linked);
        };
        let mut turn = ends.turn(port, now);
        let owed = role::link(
            free,
            (own, peer),
            role::protection(join.protection),
            &mut turn,
        )
        .ok_or(Refusal::Address)?;
        let owed = match join.protection {
            Protection::Open => owed,
            Protection::Sealed(octets) => {
                let PeerPlace::Linked(mut linked) = role::peer(&mut data, name) else {
                    return Err(Refusal::NotLinked);
                };
                let KeyPlace::Empty(empty) = linked.key() else {
                    return Err(Refusal::KeyWaits);
                };
                let room = turn.told.key_place()?;
                owed.and(empty.install(new_key(room, peer, octets), &mut turn))
            }
        };
        self.owed = self.owed.and(owed);
        Ok(())
    }

    /// Put another key in the place of a peer's.
    fn renew(&mut self, renew: Renew, now: Instant) -> Result<(), Refusal> {
        let name = named(renew.at)?;
        let (mut data, ends, port) = self.flowing().ok_or(Refusal::NotUp)?;
        let peer = ends
            .net
            .address(name.peer())
            .and_then(of)
            .ok_or(Refusal::NotLinked)?;
        let PeerPlace::Linked(mut linked) = role::peer(&mut data, name) else {
            return Err(Refusal::NotLinked);
        };
        let installed = match linked.key() {
            KeyPlace::Installed(installed) => installed,
            KeyPlace::Empty(_) => return Err(Refusal::NoKey),
            KeyPlace::Writing(_) => return Err(Refusal::KeyWaits),
        };
        let room = ends.told.key_place()?;
        let owed = installed.renew(new_key(room, peer, renew.key), &mut ends.turn(port, now));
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

    /// End a peer's link while a chain of the frames asked for is on the air, and the receive rule
    /// with the last of them. The peer's key leaves once that chain has ended.
    async fn leave(&mut self, leave: Leave, timer: &RadioTimer<'_>) -> Left {
        let asked = service::Send {
            to: leave.at,
            first: leave.first,
            frames: leave.frames,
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
        let name = named(at)?;
        let (mut data, ends, port) = self.flowing().ok_or(Refusal::NotUp)?;
        let out = port.queue(QueueId::new(name.peer(), PRIORITY).list()).out;
        let PeerPlace::Linked(linked) = role::peer(&mut data, name) else {
            return Err(Refusal::NotLinked);
        };
        let owed = linked.unlink(&mut ends.turn(port, now));
        if !ends.net.any_linked()
            && let ReceiveRule::Set(set) = data.rule()
        {
            set.end(port);
        }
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
        let peer = named(asked.to)?.peer();
        if self.ends.net.address(peer).is_none() {
            return Err(Refusal::NotLinked);
        }
        let until = timer.now().checked_add(BOUND).ok_or(Refusal::StepFailed)?;
        self.ends.rates.settled = Settled::default();
        self.ends.losses.0 = 0;
        self.ends.net.offer(peer, asked.first, asked.frames);
        loop {
            let passed = self.pass(timer, timer.wait_until(until)).await;
            let settled = Settled {
                lost: self.ends.losses.0,
                ..self.ends.rates.settled
            };
            if self.ends.net.received.needs_stop {
                return Ok(Settling::NeedsStop(settled));
            }
            if settled.by_interrupt.saturating_add(settled.otherwise) >= chains {
                return Ok(Settling::Settled(settled));
            }
            if let Passed::Command = passed {
                self.ends.net.withdraw();
                return Ok(Settling::Hung(settled));
            }
        }
    }

    /// What was received since this was asked last.
    fn taken(&mut self) -> Received {
        let before = self.refusals;
        let now = match self.flowing() {
            Some((data, ..)) => data.refusals(),
            None => before,
        };
        self.refusals = now;
        let received = core::mem::take(&mut self.ends.net.received);
        Received {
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
        amsdu_too_long,
        amsdu_addresses,
        reorder,
        outside_the_unit,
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
        amsdu_too_long,
        amsdu_addresses,
        reorder,
        outside_the_unit,
    ]
    .into_iter()
    .fold(0, u16::saturating_add)
}

/// A pairwise key of `peer` in its place.
fn new_key(room: EmptyKeyRoom, peer: IndividualAddress, named: Key) -> KeyRoom {
    Occupied::fill(
        room,
        NewKey {
            peer,
            key: Ccmp128Key::new(&key(named)),
            step: CcmpPacketNumberStep::ONE,
        },
    )
}

/// A count or a size of this chip.
fn count(size: usize) -> u32 {
    u32::try_from(size).unwrap_or(u32::MAX)
}

/// The peer of number `at`.
fn named(at: u8) -> Result<Name, Refusal> {
    Index::try_from_byte(at)
        .map(Name::of_index)
        .ok_or(Refusal::Peer)
}

/// The station at `address`.
const fn of(address: [u8; 6]) -> Option<IndividualAddress> {
    IndividualAddress::new(Eui48::new(address))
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
        Command::Leave(_) => Answer::Left(Left::Refused(refusal)),
        Command::Send(_) => Answer::Sent(Sent::Refused(refusal)),
        Command::Take(_) => Answer::Taken(Taken::Refused(refusal)),
        Command::Stop(_) => Answer::Stopped(Stopped::Refused(refusal)),
    }
}
