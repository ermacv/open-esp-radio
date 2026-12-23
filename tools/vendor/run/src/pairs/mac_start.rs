//! The pair of `hal_init`.
use core::future::Future as _;
use core::task::{Context, Poll, Waker};

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::{Contents, Segment};
use oer_portable_machine_model::JournalLog;
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::{Address, Image as Space};
use oer_soc_espressif_esp32s31_hal::radio::coex::CoexPti;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::ResetMac;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::{
    MacCoexEvent, MacCoexPti, MacCoexPtiSource, MacColdStartConfig, MacDelayEntropy,
    MacSlowClockCalibration, MacSlowClockCalibrationSource, MacTxPowerEntry, MacTxPowerPair,
    MacTxPowerSource,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::with_mac_parts;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;

use super::{Devices, Made, Pair, Start, Step, Structures};

/// The pair's one case.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cold;

const CASES: [Cold; 1] = [Cold];

/// The random number, and the slow clock's calibration.
const RANDOM: u8 = 14;
const CALIBRATION: u8 = 21;

/// The pair.
pub const PAIR: Pair<Cold> = Pair {
    name: "mac-start",
    vendor: "hal_init",
    ours: "oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::ResetMac::prepare",
    start: Start::MacInstalled,
    arguments: |_| Vec::new(),
    structures: Some(Structures {
        given: |_| operating_system(),
        left: |_| Vec::new(),
    }),
    pointers: &[
        ("g_osi_funcs_p", super::Pointee::Given(TABLE)),
        ("ptr_beacon_offset_funcs", super::Pointee::Given(EMPTY)),
    ],
    answers: super::Answers::Left,
    cases: &CASES,
    // Every other bit, the ready bit among them: a set and a clear both show.
    fill: 0x5555_5555,
    models: super::mac_quiet::models,
    run_ours,
    answered: &[("phy_get_max_pwr", 0)],
    differences: &["placeholder"],
    expected: super::Expected::Call(expected),
};

/// The interface's table, the functions it names, eight octets each, and the
/// memory its allocator gives: the ROM's table of the MAC's functions.
const TABLE: u32 = 0xfffc_0000;
const FUNCTIONS: u32 = 0xfffb_0000;
const ALLOCATED: u32 = 0xfffa_0000;
const FUNCTION_BYTES: u32 = 8;
/// A table another library defines, of which the installer copies entries:
/// empty, so that a call of one stops the run.
const EMPTY: u32 = 0xfff9_0000;

/// The names the vendor's calls reach that neither the library nor the ROM
/// defines, the log's, each at the interface's function that only returns.
pub const OUTSIDE: [(&str, Address<Space>); 3] = [
    ("pp_printf", Address::new(FUNCTIONS)),
    ("wifi_log", Address::new(FUNCTIONS)),
    ("sprintf", Address::new(FUNCTIONS)),
];

/// The operating system's interface as the vendor's start reads it: the
/// members it calls, by their offsets in the table, and no other.
fn operating_system() -> Vec<Segment> {
    let [_, _, high, highest] = ALLOCATED.to_le_bytes();
    // `c.li a0, value; c.jr ra`.
    let answering = |value: u8| {
        let [low, high] = (0x4501_u16 | u16::from(value & 0x1f) << 2).to_le_bytes();
        [low, high, 0x82, 0x80, 0, 0, 0, 0]
    };
    let functions = [
        // `c.jr ra`.
        [0x82, 0x80, 0, 0, 0, 0, 0, 0],
        answering(1),
        answering(RANDOM),
        answering(CALIBRATION),
        // `lui a0, ALLOCATED; c.jr ra`.
        [0x37, 0x05, high, highest, 0x82, 0x80, 0, 0],
        // `sb a0, 0(a1); c.li a0, 0; c.jr ra`: a priority goes to where the
        // caller points, here its event's own number.
        [0x23, 0x80, 0xa5, 0x00, 0x01, 0x45, 0x82, 0x80],
    ];
    let mut table = vec![0_u8; 0x200];
    for (offset, function) in [
        (0x4_usize, 1_u32),
        (0x144, 2),
        (0x148, 3),
        (0x160, 4),
        (0x1a8, 5),
    ] {
        if let Some(word) = table.get_mut(offset..offset + 4) {
            word.copy_from_slice(&(FUNCTIONS + function * FUNCTION_BYTES).to_le_bytes());
        }
    }
    vec![
        Segment::new(Address::new(TABLE), Contents::Data(table)),
        Segment::new(Address::new(FUNCTIONS), Contents::Code(functions.concat())),
        Segment::new(Address::new(ALLOCATED), Contents::Data(vec![0; 0x800])),
        Segment::new(Address::new(EMPTY), Contents::ReadOnly(vec![0; 0x100])),
    ]
}

/// The priority `EVENT`: an event's own number.
const fn priority<const EVENT: u8>() -> CoexPti {
    const {
        match CoexPti::new(EVENT) {
            Some(priority) => priority,
            None => panic!("a priority has four bits"),
        }
    }
}

/// Ours with the same answers.
struct Platform;

impl MacCoexPtiSource for Platform {
    fn mac_coex_pti(&mut self, event: MacCoexEvent) -> MacCoexPti {
        MacCoexPti::from(match event {
            MacCoexEvent::Event1 => priority::<1>(),
            MacCoexEvent::Event3 => priority::<3>(),
            MacCoexEvent::Event10 => priority::<10>(),
            MacCoexEvent::Event15 => priority::<15>(),
        })
    }
}
impl MacDelayEntropy for Platform {
    fn mac_delay_random(&mut self) -> u32 {
        RANDOM.into()
    }
}
impl MacSlowClockCalibrationSource for Platform {
    fn mac_slow_clock_calibration(&mut self) -> MacSlowClockCalibration {
        MacSlowClockCalibration::from_osi_value(CALIBRATION.into())
    }
}
impl MacTxPowerSource for Platform {
    fn mac_tx_power_pair(&mut self, _entry: MacTxPowerEntry) -> MacTxPowerPair {
        MacTxPowerPair {
            primary: 0,
            alternate: 0,
        }
    }
}

fn run_ours<'c>(
    _case: Cold,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    with_mac_parts(log, memories, |mut parts| {
        let config = MacColdStartConfig {
            handshake_deadline: Duration::from_millis(1),
            station_address: [2, 0, 0, 0, 0, 1],
            access_point_address: [2, 0, 0, 0, 0, 2],
        };
        let mut platform = Platform;
        let mut preparing = core::pin::pin!(ResetMac::for_journal(parts.access).prepare(
            &mut parts.walker,
            &mut platform,
            counter,
            config,
        ));
        match preparing
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(Ok(_prepared)) => Ok(()),
            Poll::Ready(Err((_at_rest, error))) => Err(format!("{error:?}")),
            Poll::Pending => Err("a MAC that is ready is waited for".to_owned()),
        }
    })
    .map_err(|error| format!("{error:?}"))??;
    Ok(Made::accesses(log))
}

fn expected(vendor: &[Step]) -> Vec<Step> {
    vendor.to_vec()
}
