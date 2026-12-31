//! The chip's radio, from the program's entry to a port that runs: the adoption, Wi-Fi's level and the
//! session, which answers the port's questions at once.

use core::future::Future;
use core::mem::MaybeUninit;
use core::pin::{Pin, pin};
use core::task::{Context, Poll, Waker};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::LendsRadio;

use oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth;
use oer_ip_espressif_wifi_mac_block::events::MacInterruptSeenSet;
use oer_ip_espressif_wifi_mac_block::transmit::TxInstallation;
use oer_ip_espressif_wifi_mac_block::{Addresses, MacAddress};
use oer_portable_memory_hand_over::{AffineSpscQueue, Latch};
use oer_portable_memory_placement::{Next, Place};
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::{
    Channel, ChannelWidth, PortPools, RadioPort as _, RegulatedChannel, StartPoll, SupportedChannel,
};
use oer_protocols_radio_contracts_installation::branded;
use oer_protocols_radio_regulatory::{Mbm, MilliBel, PowerLimits, TEST_DOMAIN};
use oer_soc_espressif_esp32s31_composition::early;
use oer_soc_espressif_esp32s31_drivers_radio_clocks::{RadioClocks, WifiBusHeld};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::WifiOff;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::init::MacColdStartConfig;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::MacInterruptEventRegisters;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    HandlerPend, MacRaise, NoHandler,
    life::Rights,
    link::{Link, SessionLink},
    mac_hand_over,
    wifi::{Cold, TxSide, radio::RestParts},
    wifi_interrupt as handles,
};
use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::PhyRegisters;
use oer_soc_espressif_esp32s31_drivers_radio_session::parts::split;
use oer_soc_espressif_esp32s31_drivers_watchdog::{HangReset, Holds, arm_runtime};
use oer_soc_espressif_esp32s31_hal::system::platform::Port;
use oer_soc_espressif_esp32s31_hal::system::root::{
    Armed, PlatformParts, ProgramRight, Root, WatchdogParts, Watchdogs,
};
use oer_soc_espressif_esp32s31_hal::types::SlowClockPeriod;
use oer_soc_espressif_family_drivers_usb_serial_jtag::early::Speaks;
use oer_soc_espressif_family_interrupt_table::{Entry, Here, Leaves, Table as _, WithPend};
use oer_soc_espressif_family_platform_runtime::Handoff;

use crate::numbers::{self, WIDTH};
use crate::port::{Air, Caps, Ceiling, ChipPort, Memory, Nobody, Parts, Sources, Stands, Types};
use crate::says;

oer_soc_espressif_family_platform_runtime::entry!(entered, Port);

/// The MAC's bank with what its handler raises.
type WifiPart = WithPend<MacInterruptEventRegisters, MacRaise<Nobody, Nobody>>;

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; radio: 4; }
    // The evaluator enters it where a case says that the MAC interrupts.
    wifi: WifiIrq = WifiPart => wifi_interrupt, with here, line 19, context radio, hart 0, Hardware, words 4;
}

/// The driver's own handler.
fn wifi_interrupt(part: &mut WifiPart, here: Here<'_, WifiIrq>) -> Leaves {
    handles(&mut part.part, &mut part.pend, here)
}

impl<R: Entry> HandlerPend<R> for Nobody {
    fn pend(&self, _: &Here<'_, R>) {}
}

type OfLink = ProgramRight;
type OfSeen = Next<OfLink>;
type OfFatal = Next<OfSeen>;
/// The first right of the port's own places.
pub(crate) type OfPort = Next<OfFatal>;
static LINK: Place<OfLink, MaybeUninit<Link<Nobody>>> = Place::new(MaybeUninit::uninit());
static SEEN: Place<OfSeen, Latch<MacInterruptSeenSet>> = Place::new(Latch::new());
static FATAL: Place<OfFatal, AffineSpscQueue<u32, 1>> = Place::new(AffineSpscQueue::new());

/// The memory that the MAC reaches, as the link places it.
const DMA: core::ops::Range<usize> = 0x2f00_0000..0x2f08_0000;

/// The boards' slow clock as it was measured on one of them; nothing here counts by it.
const SLOW: oer_portable_values_counter::Hertz =
    oer_portable_values_counter::Hertz::constant::<150_380>();
const HOLDS: Holds = match Holds::at(SLOW) {
    Some(holds) => holds,
    None => panic!("a watchdog's words hold it"),
};

/// The watchdogs as a runtime arms them: the adoption asks for them armed.
fn armed(parts: WatchdogParts) -> Armed {
    let WatchdogParts {
        mut main0,
        mut main1,
        mut group0,
        group1,
        rtc,
        super_watchdog,
    } = parts;
    let (group1, rtc) = arm_runtime(
        &mut group0,
        group1,
        &mut main0,
        &mut main1,
        rtc,
        HOLDS,
        HangReset::Rtc,
    );
    Armed {
        watchdogs: Watchdogs {
            main0,
            main1,
            rtc,
            super_watchdog,
        },
        group0,
        group1,
    }
}

const PHY_WIDTH: PhyChannelWidth = match WIDTH {
    ChannelWidth::Mhz20 => PhyChannelWidth::Mhz20,
    ChannelWidth::Mhz40Above => PhyChannelWidth::Mhz40SecondaryAbove,
    ChannelWidth::Mhz40Below => PhyChannelWidth::Mhz40SecondaryBelow,
};

/// What bounds the powers.
const LIMITS: PowerLimits = PowerLimits {
    antenna_gain: MilliBel::new(300),
    chip_maximum: Mbm::new(2000),
    owner_cap: None,
};

/// `future`, which waits for nobody here.
fn at_once<T>(future: Pin<&mut impl Future<Output = T>>) -> T {
    match future.poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("nothing waits here"),
    }
}

fn entered(handoff: Handoff<Port>) -> ! {
    let (rights, hart) = handoff.into_parts();
    let Ok(PlatformParts {
        mut hardware,
        interrupts,
        table: right,
        ..
    }) = Root::take(rights)
        .into_runtime(Speaks::alone(0), DMA)
        .adopt(|parts, _| Ok(armed(parts)))
    else {
        panic!("the ground is taken over");
    };
    let adopted = hart.adopt(
        InterruptTable,
        interrupts.grant,
        |grant, hart| grant.into_controller(hart),
        &mut early::Booting::of(&mut hardware),
        |_, _, _| Ok(()),
    );
    let Interrupts { wifi: token } = InterruptTable.tokens(right).0;
    let (link, rights) = hardware.rights.next();
    let (seen, rights) = rights.next();
    let (fatal, rights) = rights.next();
    let (raise, seen) = mac_hand_over(SEEN.take(seen), FATAL.take(fatal), Nobody, Nobody);
    let part = WifiPart {
        part: hardware.mac_events,
        pend: raise,
    };
    let _line = adopted.router().bind(token, part);
    let (link, session) = LINK.take(link).write(Link::new(|| Nobody)).split();
    let (_tree, shares) = hardware.clocks.running();
    let partitions = split(hardware.radio, shares.radio);
    let mut below = Below {
        clocks: partitions.clocks,
        phy: partitions.phy,
    };
    let (wifi, walker) = WifiOff::from_partition(partitions.wifi);
    let cycles = hardware.cycles;
    let memory = Memory::take(rights, walker, seen, link, cycles);
    let mut up = pin!(wifi.on(&mut below, async |on, mac| {
        let mac = on.first_reset(mac, PHY_WIDTH);
        runs(memory, session, mac, cycles).await
    }));
    let _never: (_, ()) = at_once(up.as_mut());
    says::over()
}

/// What Wi-Fi's level stands on in a program without a PHY.
struct Below {
    clocks: RadioClocks,
    phy: PhyRegisters,
}

impl LendsRadio for Below {
    type Placement = oer_portable_machine_mmio::ChipPlaces;
    fn clocks(&mut self) -> &mut RadioClocks {
        &mut self.clocks
    }
    fn write_back(&mut self, width: PhyChannelWidth, wifi: &WifiBusHeld) {
        self.phy.write_back_in_the_mac(width, wifi);
    }
}

/// The port over `mac`, started, and the case over it. It does not come back.
async fn runs<T>(
    memory: Memory,
    session: SessionLink<Nobody>,
    mac: oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::ResetMac,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
) -> T {
    let Ok(channel) = Channel::ghz2_4(1, WIDTH) else {
        panic!("channel 1");
    };
    let Ok(permitted) = TEST_DOMAIN.permit(RegulatedChannel::from(channel)) else {
        panic!("the domain permits channel 1");
    };
    let Some(channel) = SupportedChannel::<Caps>::new(permitted) else {
        panic!("the port has channel 1");
    };
    let Some(slow_clock) = SlowClockPeriod::of(SLOW) else {
        panic!("the word holds its period");
    };
    let mut parts = Parts::build(
        memory.port.lay(),
        (
            memory.rx,
            RestParts {
                ring: memory.ring,
                at: memory.at,
                line: NoHandler,
            },
        ),
        (
            Cold {
                platform: Sources,
                mac: MacColdStartConfig {
                    addresses: Addresses {
                        station: MacAddress::new(numbers::STATION),
                        access_point: MacAddress::new(numbers::ACCESS_POINT),
                    },
                    slow_clock,
                },
                ready_within: Duration::from_millis(1),
            },
            Ceiling,
            LIMITS,
        ),
        (memory.seen, memory.link),
        (cycles, Stands),
        channel,
    );
    let mut installation = MaybeUninit::uninit();
    let mut installation = TxInstallation::claim(&mut installation, memory.arena, memory.table);
    let SessionLink {
        mac: mut asks,
        mut run,
    } = session;
    let mut lent = Some(mac);
    let case = pin!(branded::<
        PortPools<
            <Types as oer_soc_espressif_esp32s31_drivers_radio_ieee80211::wifi::PortTypes>::Layout,
        >,
        core::convert::Infallible,
    >(async |mint, _grant| {
        let install = mint.into_pools();
        let tx = TxSide {
            book: memory.book,
            installation: &mut *installation,
            air: Air::build(memory.air.lay()),
        };
        let mut port: ChipPort<'_, '_> = ChipPort::over(Rights::new(install.key), tx, &mut *parts);
        let mut cx = Context::from_waker(Waker::noop());
        // The port looks for the MAC's ready edge by this time, which a turn of the loop moves.
        let mut now = Instant::from_micros(1);
        let mut starting = port.start(install.stopped, channel, now);
        // The session answers what is asked: its MAC once, and each channel as tuned.
        let running = loop {
            now = now.saturating_add(Duration::from_micros(10));
            starting = match port.poll_start(starting, &mut cx, now) {
                Ok(StartPoll::Running(running)) => break running,
                Ok(StartPoll::Pending(starting)) => starting,
                Err(_) => panic!("the port starts"),
            };
            if let Poll::Ready(reply) = pin!(asks.next()).poll(&mut cx) {
                let Some(mac) = lent.take() else {
                    panic!("one run asks for one MAC");
                };
                reply.give(Ok(mac));
            }
            if let Poll::Ready(reply) = pin!(run.channel.next()).poll(&mut cx) {
                reply.give(Ok(None));
            }
        };
        crate::network::run(&mut port, (install.data, install.gate), running)
    }));
    match at_once(case) {}
}
