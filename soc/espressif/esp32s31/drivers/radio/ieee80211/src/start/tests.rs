use crate::over_journal::at_reset;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use oer_ip_espressif_wifi_mac_block::MacAddress;
use oer_ip_espressif_wifi_mac_block::RxUnitsPerInterrupt;
use oer_ip_espressif_wifi_mac_model::{edge::MacReadyEdge, words};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::regions;

use crate::init::MacDelayEntropy;
use crate::over_journal::{MacParts, with_mac_parts};
use oer_portable_machine_model::{Direction, JournalLog, Place, Unmarked, host_idle::HostIdle};
use oer_portable_time_contracts_clock::Clock;

use super::*;

type Log = JournalLog<MacReadyEdge<FromFacts>, Unmarked>;

struct Sources;

/// The rate that the bootstrap measures on one of the boards, by its period.
const SLOW_CLOCK: oer_soc_espressif_esp32s31_hal::types::SlowClockPeriod =
    match oer_soc_espressif_esp32s31_hal::types::SlowClockPeriod::of(
        oer_portable_values_counter::Hertz::constant::<150_380>(),
    ) {
        Some(period) => period,
        None => panic!("the word holds its period"),
    };

impl MacDelayEntropy for Sources {
    fn mac_delay_random(&mut self) -> u32 {
        3
    }
}

/// What a preparation came to whose edge comes as `edge` says from its asking, how often it looked, and
/// the time it took.
fn preparing(edge: HostIdle, deadline: Duration) -> (Result<(), ()>, usize, Duration) {
    let log: Log = JournalLog::new(MacReadyEdge::new(
        regions::wifi_mac::REGION,
        edge,
        FromFacts,
    ));
    let clock = &log;
    let began = Clock::now(clock);
    let answer = with_mac_parts(&log, |parts| {
        let MacParts {
            access, mut walker, ..
        } = parts;
        let config = MacColdStartConfig {
            addresses: oer_ip_espressif_wifi_mac_block::Addresses {
                station: MacAddress::new([2, 0, 0, 0, 0, 1]),
                access_point: MacAddress::new([2, 0, 0, 0, 0, 2]),
            },
            slow_clock: SLOW_CLOCK,
        };
        let mut sources = Sources;
        let preparing = pin!(prepare(
            at_reset(access),
            &mut walker,
            &mut sources,
            (config, RxUnitsPerInterrupt::Eight),
            (clock, deadline),
        ));
        match preparing.poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(answer) => answer.map(|_| ()).map_err(|_halted| ()),
            Poll::Pending => panic!("a clock that skips its waits is waited for"),
        }
    });
    let looks = log.accesses();
    let looks = looks.iter().filter(|access| {
        access.direction == Direction::Read
            && access.place() == Place::at(regions::wifi_mac::REGION, words::COLD_HANDSHAKE)
    });
    // The asking's own read before its write is the first.
    let looks = looks.count() - 1;
    let took = Clock::now(clock).saturating_duration_since(began);
    (answer, looks, took)
}

const DEADLINE: Duration = Duration::from_micros(100);

/// An edge that comes `micros` behind its asking.
const fn behind(micros: u64) -> HostIdle {
    HostIdle::AfterEachCommand(Duration::from_micros(micros))
}

#[test]
fn an_edge_that_is_there_is_waited_for_by_nobody() {
    let (answer, looks, took) = preparing(HostIdle::AtFirstRead, DEADLINE);
    assert_eq!((answer, looks, took), (Ok(()), 1, Duration::ZERO));
}

#[test]
fn the_edge_is_looked_at_every_ten_microseconds() {
    for edge in [21, 30] {
        let (answer, looks, took) = preparing(behind(edge), DEADLINE);
        assert_eq!(
            (answer, looks, took),
            (Ok(()), 4, Duration::from_micros(30)),
            "{edge}"
        );
    }
}

/// The look at the deadline is the last: an edge that comes with it is taken.
#[test]
fn the_last_look_is_at_the_deadline() {
    let (answer, looks, took) = preparing(behind(100), DEADLINE);
    assert_eq!((answer, looks, took), (Ok(()), 11, DEADLINE));
    for late in [behind(101), HostIdle::NeverAfterCommand] {
        let (answer, looks, took) = preparing(late, DEADLINE);
        assert_eq!((answer, looks, took), (Err(()), 11, DEADLINE));
    }
}
