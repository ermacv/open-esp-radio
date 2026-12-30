//! The image's start on the ESP32-S31, and the one module that names the chip.
//!
//! [`start`] makes everything but the network and places it. What stays for good on hart 0 then lies in the frames
//! of the two functions behind it, neither of which returns: the futures of the radio in [`runs`], those of the
//! console in [`users`], which has the executor run all of them. The network is made on hart 1, in [`network`].

use core::convert::Infallible;
use core::future::Future;
use core::mem::MaybeUninit;
use core::pin::Pin;

use embassy_futures::select::select;
use oer::esp32s31::aes::{CryptoSource, aes_engine};
use oer::esp32s31::station::{
    self, Addresses, Caps, Heard, NetPort, NetworkBrand, Random, TellsLevel as Level,
};
use oer::esp32s31::{
    Chip, Entropy, InterruptTable, Interrupts, Last, Root, Runner, StartFault, Time, Waits,
    console, idle_of, name,
    secondary::{self, OnHart1},
};
use oer::network::Eui48;
use oer::network::core::NetworkClaim;
use oer::network::runtime::ConfigurationWatch;
use oer::station::{Engines, Pair};
use oer::time::{Clock, Timer};
use oer_hil_agent::{Mount, Writer};
use oer_hil_services_station::{DatagramsMoved, MoveDatagrams, MoveStream, Request, StreamMoved};
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Exchange};
use oer_portable_memory_hand_over::one_context::Latest;
use oer_portable_memory_placement::{Next, Place, Right, pinned, zeroed::zeroed};

use oer_hil_images_station::commands::{AsksStanding, Commands};
use oer_hil_images_station::place::{self, Ends, Made, Places};
use oer_hil_images_station::settings::start::{PHY, SETTINGS};
use oer_hil_images_station::speed::Idles;
use oer_hil_images_station::stands::{Address, NOTHING, Reads, follow};
use oer_hil_images_station::{echo, services};

/// The console's state: only the console's future touches it.
static WRITER: Place<OfWriter, Writer> = Place::new(Writer::new());
type OfWriter = station::OfProgram;
type OfMemory = Next<OfWriter>;
/// The network, in memory the boot zeroes. Hart 1 alone reaches it.
static NETWORK: Place<OfMemory, Places<NetworkBrand, NetPort>> = Place::new(zeroed());
type OfAddress = Next<OfMemory>;
/// The network's address, as it says it on hart 1.
static ADDRESS: Place<OfAddress, ConfigurationWatch> = Place::new(ConfigurationWatch::new());
type OfSpeed = Next<OfAddress>;
type OfStreams = Next<OfSpeed>;
type OfLease = Next<OfStreams>;
type OfErrand = Next<OfLease>;
secondary::placed_static! {
    /// The host's questions for datagrams, to the owner of the network's socket.
    static SPEED: Place<OfSpeed, Exchange<MoveDatagrams, DatagramsMoved>> = Place::new(Exchange::new()), in critical_data "speed";
    /// Those for a stream, to the owner of the server's seat.
    static STREAMS: Place<OfStreams, Exchange<MoveStream, StreamMoved>> = Place::new(Exchange::new()), in critical_data "streams";
    /// The console's question for the network's address, to the network's users.
    static LEASE: Place<OfLease, Exchange<(), Address>> = Place::new(Exchange::new()), in critical_data "lease";
    /// What hart 1 is lent.
    static ERRAND: Place<OfErrand, MaybeUninit<Errand>> = Place::new(MaybeUninit::uninit()), in critical_data "errand";
}

/// What hart 1 is lent.
enum Errand {
    /// Make the network and run it.
    Network(Parts),
    /// It has the network, and gives nothing back.
    Runs,
}

/// What the network is made of, and what it and its users have.
struct Parts {
    network: NetworkClaim<NetworkBrand>,
    memory: Right<OfMemory>,
    /// The station's address, and where its numbers begin.
    own: (Eui48, u64),
    port: &'static mut NetPort,
    address: Right<OfAddress>,
    speed: Answering<'static, MoveDatagrams, DatagramsMoved>,
    streams: Answering<'static, MoveStream, StreamMoved>,
    lease: Answering<'static, (), Address>,
    alarm: secondary::HartAlarm1,
    cache: CacheCounters,
    claims: oer_hil_images_station::claims::Claims,
}

/// MEASURE (770/10): what hart 1 does in a window.
struct Hart1<'a> {
    hart: &'a oer_portable_machine_riscv::OnHart<1>,
    cache: core::cell::RefCell<CacheCounters>,
    from: core::cell::Cell<[u64; 2]>,
    claims: oer_hil_images_station::claims::Claims,
}

fn own_counts() -> [u64; 2] {
    [
        oer_portable_machine_riscv::cycle64().count(),
        oer_portable_machine_riscv::instret64(),
    ]
}

impl Idles for Hart1<'_> {
    fn idle(&self) -> Option<oer::time::Duration> {
        idle_of(self.hart).map(|account| account.idle)
    }
    fn writes(&self, to: &mut [u8], how: told::Text, with: u8) {
        self.claims.writes(to, how, with);
    }
    fn claimed(&self) -> u32 {
        self.claims.claimed()
    }
    fn begin_here(&self) {
        self.cache
            .borrow_mut()
            .start(Bus::Ibus1.set().union(Bus::Dbus1.set()));
        self.from.set(own_counts());
    }
    fn counted_here(&self) -> Option<told::Spent> {
        let ([cycles, instructions], [c0, i0]) = (own_counts(), self.from.get());
        let seen = self.cache.borrow().snapshot();
        let none = told::Work {
            cycles: 0,
            instructions: 0,
            entries: 0,
        };
        Some(told::Spent {
            us: 0,
            idle_us: 0,
            all: told::Work {
                cycles: cycles.wrapping_sub(c0),
                instructions: instructions.wrapping_sub(i0),
                entries: 0,
            },
            level: none,
            handlers: none,
            code: told::Bus {
                lines_filled: seen.ibus1.lines_filled,
                cycles_waited: seen.ibus1.waited.count(),
                overflowed: seen.ibus1.overflowed,
            },
            data: told::Bus {
                lines_filled: seen.dbus1.lines_filled,
                cycles_waited: seen.dbus1.waited.count(),
                overflowed: seen.dbus1.overflowed,
            },
        })
    }
}

#[cfg(oer_profile)]
use oer::esp32s31::sampler::{self, Harts, Memory, Opened, SAMPLES, SampleToken};
#[cfg(oer_profile)]
use oer_hil_services_profile::sampler as profile;

#[cfg(oer_profile)]
sampler::placed_static! {
    /// The samples of the program counter, until the host has them.
    static SAMPLER: Place<Next<OfErrand>, Memory<SAMPLES>> = Place::new(Memory::new()), in critical_data "sampler";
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

use oer_hil_services_station as told;
use oer_soc_espressif_esp32s31_ip_cache_block::counters::{Bus, CacheCounters};

oer::esp32s31::entry!(main);
secondary::second!(Second: &'static mut Errand => second, table InterruptTable);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart, hart1) = chip.adopt_both::<Second>(InterruptTable)?;
    let Interrupts {
        alarm,
        alarm1,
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
    let (streams, rights) = rights.next();
    let (lease, rights) = rights.next();
    let (errand, rights) = rights.next();
    #[cfg(oer_profile)]
    let (rest, mut ticks) = {
        let (memory, _rights) = rights.next();
        let both = Harts::Both(hart1.counter(chip.counters));
        sampler::sampler(
            SAMPLER.take(memory),
            chip.timg1_alarm.take(),
            sample,
            (&hart, both),
        )
    };
    #[cfg(not(oer_profile))]
    drop(rights);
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
    let (ask_speed, speed) = SPEED.take(speed).split();
    let (ask_streams, streams) = STREAMS.take(streams).split();
    let (ask_lease, lease) = LEASE.take(lease).split();
    let alarm = hart1.alarm(time.clock, alarm1, time.alarm0);
    // The network runs there for good, so the end of the run is nobody's to wait for.
    let _running = hart1.run(ERRAND.take(errand).write(Errand::Network(Parts {
        network,
        memory,
        own: (addresses.station.get(), u64::from(seed)),
        port: net,
        address,
        speed,
        streams,
        lease,
        alarm,
        cache: chip.cache_counters,
        claims: oer_hil_images_station::claims::Claims::over(chip.cache),
    })));

    let mut clocks = chip.crypto_clocks.sharing(shares.crypto);
    let mut clocks = clocks.on(CryptoSource::Reference240);
    let clocks = clocks.lend();
    let (mut blocks, mut hashes) = (chip.aes.into_polled(), chip.sha.into_polled());
    let mut engines = Pair {
        aes: aes_engine(&mut blocks, clocks.aes, chip.cycles),
        hash: station::sha_engine(&mut hashes, clocks.sha, chip.cycles),
    };
    let on_hart = hart.on_hart();
    #[cfg(oer_profile)]
    let sampler = rest.on(&mut ticks, &on_hart);
    #[cfg(not(oer_profile))]
    let sampler = core::marker::PhantomData::<&()>;
    let console = console::device(&hart, chip.console, console_usb, shares.console);
    let (timer, curve_timer) = (own.timer(), own.timer());
    let lines = chip.software_interrupts;
    pinned!(curves = curve.run(clocks.ecc, curve_timer));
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
            lease: ask_lease,
            sampler,
            station: Commands::over(
                asks,
                secrets,
                (counted, ask_speed, ask_streams),
                PHY,
                (time.clock, || idle_of(&on_hart).map(|account| account.idle)),
            ),
        },
    ) {}
}

/// What the console has.
struct Beside<'a, C, I> {
    runner: Runner<'a>,
    /// The station's address.
    own: Eui48,
    clock: C,
    console: console::ConsoleDevice,
    boot: u64,
    last: &'a Last,
    writer: &'static mut Writer,
    /// The end that asks for the network's address.
    lease: Asking<'static, (), Address>,
    sampler: Sampler<'a>,
    /// The host's commands, and where the station stands.
    station: (
        Commands<'static, Caps, Heard, Level, C, I>,
        AsksStanding<'static>,
    ),
}

/// The radio's futures lie here, and none of them ends.
fn runs<C: Clock, I: Idles>(
    (session, controller, curves): (
        station::Session,
        station::Controller,
        Pin<&mut impl Future<Output = ()>>,
    ),
    (engines, random): (&mut impl Engines, &mut Random),
    timer: &impl Timer,
    beside: Beside<'_, C, I>,
) -> Infallible {
    pinned!(radio = session.run(timer));
    pinned!(control = controller.run(engines, random, timer));
    users((radio, control, curves), timer, beside)
}

/// Those of the console lie here, and the executor runs all of them for good.
fn users<C: Clock, I: Idles>(
    (radio, control, curves): (
        Pin<&mut impl Future<Output = ()>>,
        Pin<&mut impl Future<Output = ()>>,
        Pin<&mut impl Future<Output = ()>>,
    ),
    timer: &impl Timer,
    beside: Beside<'_, C, I>,
) -> Infallible {
    let Beside {
        runner,
        own,
        clock,
        mut console,
        boot,
        last,
        writer,
        lease,
        sampler,
        station: (commands, standing),
    } = beside;
    let on_hart = runner.hart.on_hart();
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
    pinned!(follows = follow(standing, lease, &clock, &stands));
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
        (Root::new(follows), Root::new(host)),
    ))
}

/// Hart 1: the network is made here, where its task runs, and runs for good.
fn second(hart: &mut OnHart1<'_, Second>, errand: &'static mut Errand) -> &'static mut Errand {
    if let Errand::Network(parts) = core::mem::replace(errand, Errand::Runs) {
        network(hart, parts);
    }
    errand
}

/// Make the network of `parts` and run it with its users.
fn network(hart: &mut OnHart1<'_, Second>, parts: Parts) {
    let Parts {
        network,
        memory,
        own,
        port,
        address,
        mut speed,
        streams: mut asked_streams,
        mut lease,
        alarm,
        cache,
        claims,
    } = parts;
    let Made { mut service, ends } = place::network(network, NETWORK.take(memory), own);
    let Ends { mut udp, mut tcp } = ends;
    let address = service.watch(ADDRESS.take(address));
    let waits = Waits::new();
    let own = alarm.waits(&waits);
    let timer = own.timer();
    let on_hart = hart.on_hart();
    let idles = Hart1 {
        hart: &on_hart,
        cache: core::cell::RefCell::new(cache),
        from: core::cell::Cell::new([0; 2]),
        claims,
    };
    {
        pinned!(
            net = async {
                // Nobody stops it: whatever ends a run, the next goes on.
                loop {
                    service.run(port, &timer, &mut ()).await;
                }
            }
        );
        pinned!(
            echoes = async {
                pinned!(datagrams = echo::datagrams(&mut udp, &mut speed, &timer, &idles));
                pinned!(streams = echo::streams(&mut tcp, &mut asked_streams, &timer, &idles));
                pinned!(addresses = echo::addresses(address, &mut lease));
                select(select(datagrams, streams), addresses).await;
            }
        );
        let _alarm = hart.run(own, (Root::new(net), Root::new(echoes)));
    }
}
