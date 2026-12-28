//! The chip's radio, from its root to a MAC at its reset.

use core::future::Future;
use core::mem::MaybeUninit;
use core::pin::pin;
use core::task::{Context, Poll, Waker};

use oer_portable_memory_placement::Place;
use oer_soc_espressif_esp32s31_drivers_watchdog::{HangReset, Holds, arm_runtime};
use oer_soc_espressif_esp32s31_hal::radio::domain::RadioDomain;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::WifiOff;
use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::PhyChannelWidth;
use oer_soc_espressif_esp32s31_hal::system::platform::Port;
use oer_soc_espressif_esp32s31_hal::system::root::{ProgramRight, Root, WatchdogParts, Watchdogs};
use oer_soc_espressif_family_boot::adoption;
use oer_soc_espressif_family_drivers_usb_serial_jtag::early::Speaks;
use oer_soc_espressif_family_platform_runtime::Handoff;

use crate::cases::{self, mark};

oer_soc_espressif_family_platform_runtime::entry!(entered, Port);

static DOMAIN: Place<ProgramRight, MaybeUninit<RadioDomain>> = Place::new(MaybeUninit::uninit());

/// The DMA memory of the program, as its link places it.
const DMA: core::ops::Range<usize> = 0x2f00_0000..0x2f08_0000;

/// The rate at which the boards' slow clock was measured; nothing here counts by it.
const HOLDS: Holds = match Holds::at(oer_portable_values_counter::Hertz::constant::<150_380>()) {
    Some(holds) => holds,
    None => panic!("a watchdog's words hold it"),
};

/// The watchdogs as a runtime arms them: the adoption asks for them armed.
fn armed(parts: WatchdogParts) -> Watchdogs {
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
    Watchdogs {
        main0,
        main1,
        group0,
        group1,
        rtc,
        super_watchdog,
    }
}

fn entered(handoff: Handoff<Port>) -> ! {
    let _case = cases::chosen();
    let (rights, _hart) = handoff.into_parts();
    let owners = Root::take(rights).into_runtime(Speaks::alone(0), DMA);
    let Ok(parts) = adoption::initialize(owners, |parts| Ok(armed(parts))) else {
        panic!("the watchdogs are armed");
    };
    let hardware = parts.hardware;
    let (place, _rights) = hardware.rights.next();
    let (mut domain, partitions) = hardware.radio.split(DOMAIN.take(place));
    let (wifi, _walker) = WifiOff::from_partition(partitions.wifi);
    let up = pin!(wifi.on(&mut *domain, async |on, mac| {
        let mac = on.first_reset(mac, PhyChannelWidth::Mhz20);
        mark(1);
        (mac.into(), ())
    }));
    let mut cx = Context::from_waker(Waker::noop());
    let Poll::Ready(_) = Future::poll(up, &mut cx) else {
        panic!("nothing waits");
    };
    mark(2);
    cases::over()
}
