//! The start on the ESP32-S31 of an image on one hart, and the one module that names the chip.
//!
//! [`start`] makes everything and places it. What stays for good then lies in the frames of the two functions
//! behind it, neither of which returns: the futures of the radio in [`runs`], those of its users in
//! [`users`], which has the executor run all of them.

use core::convert::Infallible;
use core::future::Future;
use core::pin::Pin;

use embassy_futures::select::select;
use oer::esp32s31::aes::{CryptoSource, aes_engine};
use oer::esp32s31::station::{
    self, Addresses, Caps, Heard, NetPort, NetworkBrand, Random, TellsLevel as Level,
};
use oer::esp32s31::{
    Chip, Entropy, InterruptTable, Interrupts, Last, Root, Runner, StartFault, Time, Waits,
    console, idle_of, name,
};
use oer::network::Eui48;
use oer::network::runtime::{ConfigurationWatch, LongestTurn};
use oer::station::{Engines, Pair};
use oer::time::{Clock, Timer};
use oer_hil_agent::{Mount, Writer};
use oer_hil_services_station::{DatagramsMoved, MoveDatagrams, Request};
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Exchange};
use oer_portable_memory_hand_over::one_context::Latest;
use oer_portable_memory_placement::{Next, Place, pinned, zeroed::zeroed};

use crate::commands::{AsksStanding, Commands};
use crate::place::{self, Ends, Made, Places};
use crate::settings::start::{PHY, SETTINGS};
use crate::speed::{Idles, NothingBeside, whole};
use crate::stands::{Address, NOTHING, Reads, follow};
use crate::{echo, services};
use oer_soc_espressif_esp32s31_composition::start::SystemClock;
use oer_soc_espressif_esp32s31_ip_cache_block::counters::{Bus, CacheCounters};

/// The console's state: only the console's future touches it.
static WRITER: Place<OfWriter, Writer> = Place::new(Writer::new());
type OfWriter = station::OfProgram;
type OfMemory = Next<OfWriter>;
/// The network, in memory the boot zeroes.
static NETWORK: Place<OfMemory, Places<NetworkBrand, NetPort>> = Place::new(zeroed());
type OfAddress = Next<OfMemory>;
/// The network's address, as it says it.
static ADDRESS: Place<OfAddress, ConfigurationWatch> = Place::new(ConfigurationWatch::new());
type OfSpeed = Next<OfAddress>;
/// The host's questions for datagrams, to the owner of the network's socket.
static SPEED: Place<OfSpeed, Exchange<MoveDatagrams, DatagramsMoved>> = Place::new(Exchange::new());
type OfLease = Next<OfSpeed>;
/// The console's question for the network's address, to the network's users.
static LEASE: Place<OfLease, Exchange<(), Address>> = Place::new(Exchange::new());

#[cfg(oer_profile)]
use oer::esp32s31::sampler::{self, Harts, Memory, Opened, SAMPLES, SampleToken};
#[cfg(oer_profile)]
use oer_hil_services_profile::sampler as profile;

#[cfg(oer_profile)]
sampler::placed_static! {
    /// The samples of the program counter, until the host has them.
    static SAMPLER: Place<Next<OfLease>, Memory<SAMPLES>> = Place::new(Memory::new()), in critical_data "sampler";
}

/// What an image of the class `profile` serves beside its own: the sampler.
#[cfg(oer_profile)]
type Sampler<'a> = Opened<'a, SampleToken, SAMPLES>;
#[cfg(not(oer_profile))]
type Sampler<'a> = core::marker::PhantomData<&'a ()>;
#[cfg(oer_profile)]
type Requests = oer_hil_agent::Either<profile::Request, Request>;
#[cfg(not(oer_profile))]
type Requests = Request;

/// Nothing of the profile is a command.
#[cfg(oer_profile)]
struct NoCommand;
#[cfg(oer_profile)]
impl profile::Commander for NoCommand {}

/// Start the image on `chip`, whose radio and network share hart 0.
///
/// # Errors
///
/// The step that refused.
pub fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        wake,
        ecc,
        radio,
        radio_alarm,
        wifi,
        #[cfg(oer_profile)]
        sample,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm1);
    let mut entropy = Entropy::new(chip.entropy, chip.cycles);
    let boot = oer_hil_agent::boot_identity(&mut entropy)?;
    let seed = entropy.random().map_err(|_| name!("entropy"; 32))?;
    let addresses = Addresses::read(chip.efuse).map_err(|_| name!("address"; 32))?;
    let (_clocks, shares) = chip.clocks.running();
    let (station, rights) = station::start(
        &hart,
        chip.rights,
        station::Rows {
            radio,
            radio_alarm,
            wifi,
            ecc,
        },
        station::Devices {
            radio: chip.radio,
            reference: shares.radio,
            mac_events: chip.mac_events,
            alarm: chip.timg0_alarm.take(),
            ecc: chip.ecc,
            pend_lines: chip.pend_lines,
            cycles: chip.cycles,
        },
        (
            station::Identity {
                addresses,
                seed,
                slow_clock: station::slow_clock_period()?,
            },
            time.clock,
        ),
        &SETTINGS,
    )?;
    let (writer, rights) = rights.next();
    let (memory, rights) = rights.next();
    let (address, rights) = rights.next();
    let (speed, rights) = rights.next();
    let (lease, rights) = rights.next();
    #[cfg(oer_profile)]
    let (rest, mut ticks) = {
        let (memory, _rights) = rights.next();
        sampler::sampler(
            SAMPLER.take(memory),
            chip.timg1_alarm.take(),
            sample,
            (&hart, Harts::Own),
        )
    };
    #[cfg(not(oer_profile))]
    drop(rights);
    #[cfg(oer_profile)]
    let on_hart = hart.on_hart();
    #[cfg(oer_profile)]
    let sampler = rest.on(&mut ticks, &on_hart);
    #[cfg(not(oer_profile))]
    let sampler = core::marker::PhantomData::<&()>;
    let station::Station {
        session,
        controller,
        curve,
        asks,
        secrets,
        counted,
        network,
        net,
    } = station;
    let made = place::network(
        network,
        NETWORK.take(memory),
        (addresses.station.get(), u64::from(seed)),
        LongestTurn::SHORT,
    );

    let mut clocks = chip.crypto_clocks.sharing(shares.crypto);
    let mut clocks = clocks.on(CryptoSource::Reference240);
    let clocks = clocks.lend();
    let (mut blocks, mut hashes) = (chip.aes.into_polled(), chip.sha.into_polled());
    let mut engines = Pair {
        aes: aes_engine(&mut blocks, clocks.aes, chip.cycles),
        hash: station::sha_engine(&mut hashes, clocks.sha, chip.cycles),
    };
    let console = console::device(&hart, chip.console, console_usb, shares.console);
    let (timer, curve_timer) = (own.timer(), own.timer());
    let lines = chip.software_interrupts;
    pinned!(curves = curve.run(clocks.ecc, curve_timer));
    let (ask_speed, speed) = SPEED.take(speed).split();
    match runs(
        (session, controller, curves),
        (&mut engines, &mut Random(entropy)),
        &timer,
        Beside {
            runner: Runner {
                hart,
                own,
                watchdog: chip.watchdogs.rtc,
                line: lines.line0,
                wake,
                irq: lines.irq0,
            },
            own: addresses.station.get(),
            clock: time.clock,
            console,
            boot,
            last: &last,
            writer: WRITER.take(writer),
            network: made,
            address: ADDRESS.take(address),
            port: net,
            speed,
            lease: LEASE.take(lease).split(),
            sampler,
            station: Commands::over(
                asks,
                secrets,
                (counted, ask_speed),
                PHY,
                (time.clock, NothingBeside),
            ),
            cache: chip.cache_counters,
            level_clock: time.clock,
        },
    ) {}
}

/// MEASURE: a future whose polls are timed.
struct Timed<F>(F);

impl<F: core::future::Future + Unpin> core::future::Future for Timed<F> {
    type Output = F::Output;

    fn poll(
        mut self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<F::Output> {
        let before = oer_portable_machine_riscv::trial::hold_off();
        let from = oer_portable_machine_riscv::cycle64().count();
        let polled = core::pin::Pin::new(&mut self.0).poll(cx);
        oer_portable_machine_riscv::passes::program_polled(
            oer_portable_machine_riscv::cycle64()
                .count()
                .wrapping_sub(from) as u32,
        );
        oer_portable_machine_riscv::trial::let_in(before);
        polled
    }
}

/// MEASURE: the network's times are told to the level that polls it.
struct TellsTheLevel<C>(C);

impl<C: Clock> Clock for TellsTheLevel<C> {
    fn now(&self) -> oer::time::Instant {
        self.0.now()
    }
}

impl<C: Clock> Timer for TellsTheLevel<C> {
    fn wait_until(&self, at: oer::time::Instant) -> impl core::future::Future<Output = ()> {
        core::future::poll_fn(move |_| {
            let left = at.saturating_duration_since(self.0.now());
            if left.is_zero() {
                return core::task::Poll::Ready(());
            }
            oer_portable_machine_riscv::trial::waits(whole(left));
            core::task::Poll::Pending
        })
    }
}

/// MEASURE: the network's future, where the level finds it.
type NetRun = impl core::future::Future<Output = ()>;

#[define_opaque(NetRun)]
fn net_run(
    service: &'static mut place::Net<NetworkBrand, NetPort>,
    port: &'static mut NetPort,
    clock: SystemClock,
) -> NetRun {
    async move {
        let timer = TellsTheLevel(clock);
        // Nobody stops it: whatever ends a run, the next goes on.
        loop {
            service.run(port, &timer, &mut ()).await;
        }
    }
}

struct OfTheLevel(core::cell::UnsafeCell<Option<NetRun>>);
// SAFETY: written once by the start with the level held off, and from there on the level's alone.
unsafe impl Sync for OfTheLevel {}
static NET_RUN: OfTheLevel = OfTheLevel(core::cell::UnsafeCell::new(None));

// SAFETY: the one function of its name.
#[unsafe(no_mangle)]
fn oer_trial_network(cx: &mut core::task::Context<'_>) {
    // SAFETY: the level's loop alone calls this, and never within itself.
    let run = unsafe { &mut *NET_RUN.0.get() };
    if let Some(run) = run {
        // SAFETY: it lies in a static and is never moved.
        let _ = core::future::Future::poll(unsafe { core::pin::Pin::new_unchecked(run) }, cx);
    }
}

/// MEASURE: what the hart counts of a window.
struct Counts<I> {
    idles: I,
    cache: core::cell::RefCell<CacheCounters>,
    from: core::cell::Cell<[u64; 2]>,
}

fn own_counts() -> [u64; 2] {
    [
        oer_portable_machine_riscv::cycle64().count(),
        oer_portable_machine_riscv::instret64(),
    ]
}

impl<I: Fn() -> Option<oer::time::Duration>> Idles for Counts<I> {
    fn idle(&self) -> Option<oer::time::Duration> {
        (self.idles)()
    }
    fn begin(&self) {
        self.cache
            .borrow_mut()
            .start(Bus::Ibus0.set().union(Bus::Dbus0.set()));
        self.from.set(own_counts());
    }
    fn counted(&self) -> Option<[u64; 10]> {
        let ([cycles, instructions], [c0, i0]) = (own_counts(), self.from.get());
        let s = self.cache.borrow().snapshot();
        Some([
            cycles.wrapping_sub(c0),
            instructions.wrapping_sub(i0),
            s.ibus0.hits.into(),
            u64::from(s.ibus0.waited.count()),
            s.ibus0.lines_filled.into(),
            s.dbus0.accesses.into(),
            u64::from(s.dbus0.waited.count()),
            s.dbus0.lines_filled.into(),
            s.dbus0.lines_written_back.into(),
            u64::from(s.ibus0.overflowed) * 2 + u64::from(s.dbus0.overflowed),
        ])
    }
}

/// What the users of the radio have.
struct Beside<'a, C> {
    cache: CacheCounters,
    level_clock: SystemClock,
    runner: Runner<'a>,
    /// The station's address.
    own: Eui48,
    clock: C,
    console: console::ConsoleDevice,
    boot: u64,
    last: &'a Last,
    writer: &'static mut Writer,
    network: Made<NetworkBrand, NetPort>,
    address: &'static mut ConfigurationWatch,
    port: &'static mut NetPort,
    /// The host's questions for datagrams.
    speed: Answering<'static, MoveDatagrams, DatagramsMoved>,
    /// The end that asks for the network's address, and the one that answers.
    lease: (
        Asking<'static, (), Address>,
        Answering<'static, (), Address>,
    ),
    sampler: Sampler<'a>,
    /// The host's commands, and where the station stands.
    station: (
        Commands<'static, Caps, Heard, Level, C, NothingBeside>,
        AsksStanding<'static>,
    ),
}

/// The radio's futures lie here, and none of them ends.
fn runs<C: Clock>(
    (session, controller, curves): (
        station::Session,
        station::Controller,
        Pin<&mut impl Future<Output = ()>>,
    ),
    (engines, random): (&mut impl Engines, &mut Random),
    timer: &impl Timer,
    beside: Beside<'_, C>,
) -> Infallible {
    pinned!(radio = session.run(timer));
    pinned!(control = controller.run(engines, random, timer));
    users((radio, control, curves), timer, beside)
}

/// Those of its users lie here, and the executor runs all of them for good.
fn users<C: Clock>(
    (radio, control, curves): (
        Pin<&mut impl Future<Output = ()>>,
        Pin<&mut impl Future<Output = ()>>,
        Pin<&mut impl Future<Output = ()>>,
    ),
    timer: &impl Timer,
    beside: Beside<'_, C>,
) -> Infallible {
    let Beside {
        runner,
        own,
        clock,
        mut console,
        boot,
        last,
        writer,
        network: Made { service, ends },
        address,
        port,
        mut speed,
        lease: (ask_lease, mut leased),
        sampler,
        station: (commands, standing),
        cache,
        level_clock,
    } = beside;
    let Ends { mut udp, mut tcp } = ends;
    let on_hart = runner.hart.on_hart();
    let idles = Counts {
        idles: || idle_of(&on_hart).map(|account| account.idle),
        cache: core::cell::RefCell::new(cache),
        from: core::cell::Cell::new([0; 2]),
    };
    let address = service.watch(address);
    let stands = Latest::new(NOTHING);
    let reads = Reads {
        stands: &stands,
        own,
        clock: &clock,
    };
    #[cfg(oer_profile)]
    let (mut reads, mut commands) = (
        (oer_hil_agent::profile::served(sampler), reads),
        (NoCommand, commands),
    );
    #[cfg(not(oer_profile))]
    let (core::marker::PhantomData, mut reads, mut commands) = (sampler, reads, commands);
    {
        let before = oer_portable_machine_riscv::trial::hold_off();
        // SAFETY: the level is held off, and nobody else reaches it.
        unsafe { *NET_RUN.0.get() = Some(net_run(service, port, level_clock)) };
        oer_portable_machine_riscv::trial::let_in(before);
    }
    pinned!(
        echoes = async {
            pinned!(datagrams = echo::datagrams(&mut udp, &mut speed, timer, &idles));
            pinned!(streams = echo::streams(&mut tcp, timer));
            pinned!(addresses = echo::addresses(address, &mut leased));
            select(select(datagrams, streams), addresses).await;
        }
    );
    pinned!(follows = follow(standing, ask_lease, &clock, &stands));
    pinned!(
        host = async {
            let mut console = console.on(&on_hart, timer).await;
            oer_hil_agent::serve::<Requests, _, _>(
                console.stream(),
                boot,
                last,
                services::IMAGE,
                Mount {
                    writer,
                    observer: &mut reads,
                    commander: &mut commands,
                    lanes: &mut oer_hil_agent::lanes::Lanes::none(),
                },
            )
            .await;
        }
    );
    runner.run((
        (Root::new(radio), (Root::new(control), Root::new(curves))),
        (
            Root::new(core::pin::pin!(Timed(echoes))),
            (Root::new(follows), Root::new(host)),
        ),
    ))
}
