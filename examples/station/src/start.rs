//! The application's start on the ESP32-S31, and the one module that names the chip.
//!
//! [`start`] makes everything and places it, and never returns: the futures lie in the frames of the two functions behind it,
//! those of the radio in [`runs`] and the program's in [`users`].

use core::convert::Infallible;
use core::future::Future;
use core::pin::Pin;

use oer::esp32s31::aes::{CryptoSource, aes_engine};
use oer::esp32s31::host_link::{Image, Mount, SaysWell, boot_identity, serve};
use oer::esp32s31::station::{self, Addresses, Asks, NetPort, NetworkBrand, Random};
use oer::esp32s31::{
    Chip, Entropy, InterruptTable, Interrupts, Root, Runner, StartFault, Time, Waits, Well,
    console, name,
};
use oer::host_link::{
    Ipv4, Lane, LaneEnd, LanePlace, Lanes, Level, Logs, NoRequests, Text, Writer, image_keys, log,
    text,
};
use oer::network::runtime::ConfigurationWatch;
use oer::station::{
    Asker, Engines, LinkStands, Network, NetworkName, Pair, Passphrase, Password,
    StaDisconnectReason, StaProfile, StationFailure,
};
use oer::time::{Clock, Timer};
use oer_portable_memory_placement::{Next, Occupied, Place, pinned, zeroed::zeroed};

use crate::link;
use crate::network::{self, Net, Places};
use crate::settings::NETWORK;
use crate::settings::start::{PHY, SETTINGS};

type OfWriter = station::OfProgram;
/// The link's state: only its task touches it.
static WRITER: Place<OfWriter, Writer> = Place::new(Writer::new());
type OfMemory = Next<OfWriter>;
/// The network, in memory the boot zeroes.
static MEMORY: Place<OfMemory, Places<NetworkBrand, NetPort>> = Place::new(zeroed());
type OfAddress = Next<OfMemory>;
/// The network's address, as it says it.
static ADDRESS: Place<OfAddress, ConfigurationWatch> = Place::new(ConfigurationWatch::new());
/// The lines that a lane has until the link says them.
const LINES: usize = 16;
type OfLink = Next<OfAddress>;
/// The lane of the task that keeps the link.
static LINK: Place<OfLink, LanePlace<LINES>> =
    Place::new(LanePlace::new(Logs::FromTheStart(Level::Info)));
type OfLease = Next<OfLink>;
/// That of the task that says the address.
static LEASE: Place<OfLease, LanePlace<LINES>> =
    Place::new(LanePlace::new(Logs::FromTheStart(Level::Info)));

image_keys! {
    /// What the host link answers by itself: the program serves nothing of its own.
    KEYS = []
}

const IMAGE: Image = Image {
    keys: KEYS,
    well: SaysWell::Program,
};

oer::esp32s31::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let (chip, irq, hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        wake,
        ecc,
        radio,
        radio_alarm,
        wifi,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm1);
    let mut entropy = Entropy::new(chip.entropy, chip.cycles);
    let boot = boot_identity(&mut entropy)?;
    let seed = entropy.random().map_err(|_| name!("entropy"; 32))?;
    let addresses = Addresses::read(chip.efuse).map_err(|_| name!("address"; 32))?;
    let (_clocks, shares) = chip.clocks.running();
    let (made, rights) = station::start(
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
    let (of_link, rights) = rights.next();
    let (of_lease, _rights) = rights.next();
    let station::Station {
        session,
        controller,
        curve,
        asks,
        secrets,
        network: right,
        net,
        counted: _,
    } = made;
    let service = network::network(
        right,
        MEMORY.take(memory),
        (addresses.station.get(), u64::from(seed)),
    );
    let mut clocks = chip.crypto_clocks.sharing(shares.crypto);
    let mut clocks = clocks.on(CryptoSource::Reference240);
    let clocks = clocks.lend();
    let (mut blocks, mut hashes) = (chip.aes.into_polled(), chip.sha.into_polled());
    let mut engines = Pair {
        aes: aes_engine(&mut blocks, clocks.aes, chip.cycles),
        hash: station::sha_engine(&mut hashes, clocks.sha, chip.cycles),
    };
    let (link, link_said) = LINK.take(of_link).split(text!("link"), time.clock);
    let (lease, lease_said) = LEASE.take(of_lease).split(text!("lease"), time.clock);
    let console = console::device(&hart, chip.console, console_usb, shares.console);
    let well = hart.well();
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
            console,
            boot,
            writer: WRITER.take(writer),
            said: [link_said, lease_said],
            well,
            network: service,
            port: net,
            address: ADDRESS.take(address),
            asks,
            secrets,
            lanes: (link, lease),
        },
    ) {}
}

/// What the program has beside its radio.
struct Beside<'a, C> {
    runner: Runner<'a>,
    console: console::ConsoleDevice,
    boot: u64,
    writer: &'static mut Writer,
    said: [LaneEnd<'static, LINES>; 2],
    well: Well,
    network: Occupied<'static, Net<NetworkBrand, NetPort>>,
    port: &'static mut NetPort,
    address: &'static mut ConfigurationWatch,
    asks: Asks,
    secrets: Asker<'static>,
    lanes: (Lane<'static, C, LINES>, Lane<'static, C, LINES>),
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

/// The program's lie here, and the executor runs all of them for good.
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
        mut console,
        boot,
        writer,
        said,
        well,
        network: mut service,
        port,
        address,
        asks,
        mut secrets,
        lanes: (mut link_lane, mut lease_lane),
    } = beside;
    let on_hart = runner.hart.on_hart();
    let mut address = service.watch(address);
    let mut lanes = Lanes::new(said);
    pinned!(
        host = async {
            let mut console = console.on(&on_hart, timer).await;
            let mount = Mount {
                writer,
                observer: &mut (),
                commander: &mut (),
                lanes: &mut lanes,
            };
            match serve::<NoRequests, _, _>(console.stream(), boot, IMAGE, mount).await {}
        }
    );
    pinned!(
        net = async {
            // Nobody stops it: whatever ends a run, the next goes on.
            loop {
                service.run(port, timer, &mut ()).await;
            }
        }
    );
    pinned!(
        stays = async {
            // It runs, whoever its router is: a program that is not well until it is linked would be a failed start
            // beside a router that is off.
            well.said();
            let Some((network, ssid)) = network() else {
                log!(
                    link_lane,
                    Warn,
                    "no network: build with OER_NETWORK and OER_PASSWORD"
                );
                return;
            };
            let Ok(secret) = secrets.secret(network).await else {
                log!(link_lane, Error, "the network's secret was not made");
                return;
            };
            let profile = StaProfile {
                ssid,
                security: secret.into(),
                phy: PHY,
            };
            let (Ok(Ok(())), _) = asks.network.ask(profile).answered().await else {
                log!(link_lane, Error, "the station does not take the network");
                return;
            };
            link::stays(asks.connect, asks.standing, timer, |stands| match stands {
                LinkStands::None => {
                    log!(link_lane, Info, "no link");
                }
                LinkStands::Linked(link) => {
                    log!(
                        link_lane,
                        Info,
                        "linked on channel {}",
                        link.channel.number()
                    );
                }
                LinkStands::Interrupted { why, again } => {
                    let pause = again.saturating_duration_since(timer.now());
                    log!(
                        link_lane,
                        Info,
                        "no link: {}, again in {} s",
                        word(*why),
                        pause.whole_secs()
                    );
                }
                LinkStands::GivenUp(why) => {
                    log!(link_lane, Warn, "the station is given up: {}", word(*why));
                }
            })
            .await;
        }
    );
    pinned!(
        leases = async {
            let mut told = None;
            loop {
                // Nobody ends this network.
                let Some(now) = address.changed().await else {
                    return;
                };
                let leased = now.ipv4().map(|leased| leased.address().octets());
                // The network says its link's changes too.
                if leased == told {
                    continue;
                }
                told = leased;
                match leased {
                    Some(octets) => {
                        log!(lease_lane, Info, "ipv4 {}", Ipv4(octets));
                    }
                    None => {
                        log!(lease_lane, Info, "no address");
                    }
                }
            }
        }
    );
    runner.run((
        (Root::new(radio), (Root::new(control), Root::new(curves))),
        (
            (Root::new(net), Root::new(host)),
            (Root::new(stays), Root::new(leases)),
        ),
    ))
}

/// The network of the build, joined by WPA3 where it has that and by WPA2 elsewhere.
fn network() -> Option<(Network, heapless::Vec<u8, 32>)> {
    let (name, password) = NETWORK?;
    let ssid = heapless::Vec::from_slice(name.as_bytes()).ok()?;
    let network = Network {
        name: NetworkName::new(name.as_bytes())?,
        password: Password::Wpa2AndWpa3(Passphrase::new(password.as_bytes())?, None),
    };
    Some((network, ssid))
}

/// The few reasons that somebody at the board can do something about.
fn word(why: StationFailure) -> Text {
    match why {
        StationFailure::Radio(_) | StationFailure::RadioOff(_) => text!("the radio failed"),
        StationFailure::NotTaken(_) => text!("the station was busy"),
        StationFailure::Station(why) => match why {
            StaDisconnectReason::NotFound { .. } => text!("the network is not there"),
            StaDisconnectReason::Lost => text!("the network is gone"),
            StaDisconnectReason::Peer { .. } => text!("the access point ended it"),
            StaDisconnectReason::Sae(_) | StaDisconnectReason::HandshakeFailed => {
                text!("the password was not taken")
            }
            _ => text!("the join came to nothing"),
        },
    }
}
