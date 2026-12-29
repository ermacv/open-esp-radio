use core::cell::Cell;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use oer_ip_espressif_wifi_mac_block::MacAddress;
use oer_ip_espressif_wifi_mac_model::words;
use oer_soc_espressif_esp32s31_testing_models::regions;

use oer_portable_machine_model::{Answers, BlockWords, JournalLog, Read, Unmarked, Write};
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_model::SkipClock;
use oer_portable_time_values::Instant;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::{
    init::MacDelayEntropy,
    registers::journal::{MacParts, with_mac_parts},
};

use super::*;

/// A MAC whose ready edge comes at a look, counted from 1; `None`: never. It reads as written
/// beside.
struct Edge {
    at: Option<u32>,
    looks: Cell<u32>,
}

impl Answers for Edge {
    fn facts(
        &self,
        region: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        oer_soc_espressif_esp32s31_testing_models::facts::of(region)
    }

    fn written(&self, _: &mut BlockWords<'_>, _: &Write) {}

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if read.region != regions::wifi_mac::REGION || read.offset != words::COLD_HANDSHAKE {
            return;
        }
        // The request's own read before its write is the first.
        self.looks.set(self.looks.get() + 1);
        let word = match self.at {
            Some(at) if self.looks.get() > at => u32::MAX,
            _ => 0,
        };
        block.set(read.offset, word);
    }
}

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

/// What a preparation on `clock` came to whose edge comes at look `at`, how often it looked, and
/// the time it took.
fn preparing(
    at: Option<u32>,
    clock: &SkipClock,
    deadline: Duration,
) -> (Result<(), NotReady>, u32, Duration) {
    let log: JournalLog<Edge, Unmarked> = JournalLog::new(Edge {
        at,
        looks: Cell::new(0),
    });
    let began = clock.now();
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
            ResetMac::for_journal(access),
            &mut walker,
            &mut sources,
            config,
            (clock, deadline),
        ));
        match preparing.poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(answer) => answer.map(|_| ()).map_err(|(_halted, why)| why),
            Poll::Pending => panic!("a clock that skips its waits is waited for"),
        }
    });
    let looks = log.answers().looks.get() - 1;
    let took = clock.now().saturating_duration_since(began);
    (answer, looks, took)
}

const DEADLINE: Duration = Duration::from_micros(100);

#[test]
fn an_edge_that_is_there_is_waited_for_by_nobody() {
    let (answer, looks, took) = preparing(Some(1), &SkipClock::new(), DEADLINE);
    assert_eq!((answer, looks, took), (Ok(()), 1, Duration::ZERO));
}

#[test]
fn the_edge_is_looked_at_every_ten_microseconds() {
    let (answer, looks, took) = preparing(Some(4), &SkipClock::new(), DEADLINE);
    assert_eq!(
        (answer, looks, took),
        (Ok(()), 4, Duration::from_micros(30))
    );
}

/// The look at the deadline is the last: an edge that comes with it is taken.
#[test]
fn the_last_look_is_at_the_deadline() {
    let (answer, looks, took) = preparing(Some(11), &SkipClock::new(), DEADLINE);
    assert_eq!((answer, looks, took), (Ok(()), 11, DEADLINE));
    let (answer, looks, took) = preparing(None, &SkipClock::new(), DEADLINE);
    assert_eq!((answer, looks, took), (Err(NotReady::NoEdge), 11, DEADLINE));
}

/// A deadline past the clock's range is no edge that did not come: the MAC is given up unasked for
/// it.
#[test]
fn a_deadline_that_the_clock_cannot_hold_is_a_refusal_of_its_own() {
    let clock = SkipClock::starting_at(Instant::from_micros(u64::MAX));
    let (answer, looks, _) = preparing(Some(1), &clock, DEADLINE);
    assert_eq!((answer, looks), (Err(NotReady::Clock), 0));
}
