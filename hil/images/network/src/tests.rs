//! The image's own composition in memory, with the scenario's host on the other
//! end of its wire: what the board runs, without the board.

use core::future::Future;
use core::pin::{Pin, pin};
use core::task::{Context, Poll, Waker};
use std::boxed::Box;
use std::string::String;

use oer::channel::{Channel, End};
use oer::network::core::{ImageNetwork, NetworkClaim};
use oer::network::runtime::{Reading, ReadingClock, Said};
use oer_hil_scenarios_network::cases::{Burst, Datagrams, Leases, Pings, Stream};
use oer_hil_scenarios_network::{Case, Device, with_host};
use oer_hil_services_ethernet::{
    Carrier, Commander as _, Frame, Give, Given, Observer as _, Take, Taken, Work, Worked,
};
use oer_portable_memory_placement::zeroed::zeroed;
use oer_portable_memory_placement::{Rights, Test};
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, Instant};

use crate::echo;
use crate::place::{Ends, Made, Places, network};
use crate::port::{DEPTH, HostPort};
use crate::services::{Asks, Host};

/// Whose the rights of these tests are.
struct ThisImage;

/// A clock whose every reading is one tick further.
struct Ticking(u64);

impl ReadingClock for Ticking {
    fn reading(&mut self) -> Reading {
        self.0 += 1;
        Reading::new(self.0)
    }
}

type Notify = oer_portable_memory_hand_over::AtomicWaker;

/// The image's tasks beside its console's, polled by the test.
struct InMemory<'a> {
    carrier: Carrier<Host<Notify, Notify>>,
    asks: Asks<Notify, Notify>,
    tasks: [Pin<&'a mut dyn Future<Output = ()>>; 2],
    clock: &'static VirtualClock,
}

impl InMemory<'_> {
    /// Let every task go as far as it does by itself.
    fn run(&mut self) {
        // More passes than any task yields between two waits.
        for _ in 0..64 {
            run_each(&mut self.tasks);
        }
    }
}

/// Poll each task once: none of them ends.
fn run_each(tasks: &mut [Pin<&mut dyn Future<Output = ()>>]) {
    let mut cx = Context::from_waker(Waker::noop());
    for task in tasks {
        assert!(task.as_mut().poll(&mut cx).is_pending(), "a task ended");
    }
}

impl Device for InMemory<'_> {
    type Failure = String;

    fn give(&mut self, part: Give) -> Result<Given, String> {
        let given = self.carrier.give(part);
        self.run();
        Ok(given)
    }

    fn take(&mut self) -> Result<Taken, String> {
        self.run();
        Ok(self.carrier.take(Take))
    }

    fn work(&mut self) -> Result<Worked, String> {
        let mut cx = Context::from_waker(Waker::noop());
        let Self { asks, tasks, .. } = self;
        let mut asked = pin!(asks.work(Work));
        for _ in 0..64 {
            if let Poll::Ready(worked) = asked.as_mut().poll(&mut cx) {
                return Ok(worked);
            }
            run_each(tasks);
        }
        Err("no answer".into())
    }

    fn now(&mut self) -> Instant {
        oer_portable_time_contracts_clock::Clock::now(self.clock)
    }

    fn rest(&mut self) {
        self.clock.advance(Duration::from_millis(1)).unwrap();
        self.run();
    }

    fn broke(&self, what: String) -> String {
        what
    }
}

type Tcp = crate::place::Tcp<ImageNetwork<Test<ThisImage>>>;

/// Run `test` with the image's composition.
fn in_memory<R>(test: impl FnOnce(&mut InMemory<'_>) -> R) -> R {
    in_memory_with(echo::streams, test)
}

/// Run `test` with the image's composition, and `streams` for its echo of streams.
fn in_memory_with<R>(
    streams: impl AsyncFnOnce(Tcp),
    test: impl FnOnce(&mut InMemory<'_>) -> R,
) -> R {
    let wire: &'static Channel<Frame, Frame, DEPTH> = Box::leak(Box::new(Channel::new()));
    let counted: &'static Channel<Work, Worked, 1> = Box::leak(Box::new(Channel::new()));
    let clock: &'static VirtualClock = Box::leak(Box::new(VirtualClock::new()));
    let carrier = Carrier::new(Host(wire.take_application().unwrap()));
    let asks = Asks(counted.take_application().unwrap());

    // The boot's zeroes, as the image has them.
    let place: &'static mut Places<
        ImageNetwork<Test<ThisImage>>,
        HostPort<Notify, Notify>,
        Ticking,
    > = Box::leak(Box::new(zeroed()));
    let (right, _rights) = Rights::<Test<ThisImage>>::of_a_test().next();
    let right = NetworkClaim::of(right);
    let port = HostPort::new(wire.take_second().unwrap());
    let Made { service, ends } = network(right, place, port, Ticking(0), 7).unwrap();
    let Ends { udp, tcp, counts } = ends;
    let asked: End<Worked, Work, 1, Notify, Notify> = counted.take_second().unwrap();
    let serve = pin!(async move {
        let _cause = service.run(clock, &mut ()).await;
    });
    let echoes = pin!(async move {
        echo::until_the_network_ends(
            pin!(echo::datagrams(udp)),
            pin!(streams(tcp)),
            pin!(echo::work(asked, counts)),
        )
        .await;
    });
    test(&mut InMemory {
        carrier,
        asks,
        tasks: [serve, echoes],
        clock,
    })
}

fn passes<C: for<'a> Case<InMemory<'a>>>(case: &C) {
    in_memory(|image| {
        if let Err(what) = with_host(image, case) {
            panic!("{what}");
        }
    });
}

/// The group's part ends with the first echo, though the counts are answered for
/// good.
#[test]
fn the_echoes_end_with_the_network() {
    let cx = &mut Context::from_waker(Waker::noop());
    for (one, other) in [(true, false), (false, true), (false, false)] {
        let echo = async |ends: bool| {
            if !ends {
                core::future::pending().await
            }
        };
        let (datagrams, streams) = (pin!(echo(one)), pin!(echo(other)));
        let work = pin!(core::future::pending::<()>());
        let group = pin!(echo::until_the_network_ends(datagrams, streams, work));
        assert_eq!(group.poll(cx).is_ready(), one || other);
    }
}

#[test]
fn the_image_leases_an_address() {
    passes(&Leases);
}

#[test]
fn the_image_echoes_datagrams_of_every_length() {
    passes(&Datagrams {
        lengths: &[1, 2, 485, 486, 998, 999, 1471, 1472],
        each: 3,
    });
}

/// Ten datagrams before any answer is taken: the wire has room for four, the
/// socket for four commands, and two blocks are left.
#[test]
fn the_image_keeps_a_burst() {
    passes(&Burst { datagrams: 10 });
}

/// The scenario tells a wrong octet from a right one.
#[test]
fn a_stream_that_comes_back_otherwise_fails_the_case() {
    let wrong = async |mut tcp: Tcp| {
        let mut connection = tcp.accept().await.unwrap();
        let (mut writer, mut reader) = connection.halves();
        while let Said::Text(text) = reader.received().await {
            let mut octets = text.octets().to_vec();
            octets[0] ^= 1;
            let mut room = writer.reserve().await.unwrap();
            room.fill(&octets).unwrap();
            assert!(room.send().is_ok());
        }
        core::future::pending().await
    };
    let failure = in_memory_with(wrong, |image| {
        with_host(image, &Stream { octets: 5000 }).unwrap_err()
    });
    assert!(failure.contains("other octets"), "{failure}");
}

#[test]
fn the_image_answers_pings() {
    passes(&Pings {
        lengths: &[0, 1, 56, 1472],
    });
}

#[test]
fn the_image_echoes_a_stream_past_every_window() {
    passes(&Stream { octets: 60_000 });
}

/// One boot serves one host after another: the lease and the seat stay good.
#[test]
fn the_image_takes_one_host_after_another() {
    in_memory(|image| {
        with_host(image, &Leases).unwrap();
        for _ in 0..3 {
            with_host(image, &Stream { octets: 5000 }).unwrap();
        }
    });
}

/// The counts are the turns since they were asked last.
#[test]
fn the_image_says_what_its_network_counted() {
    in_memory(|image| {
        with_host(image, &Leases).unwrap();
        let first = image.work().unwrap();
        assert!(first.turns > 0 && first.materialised >= 3, "{first:?}");
        // Every reading is one tick, and each stage of a turn ends by one.
        let turns = u64::from(first.turns);
        let cycles = first.cycles;
        assert_eq!(
            [cycles.intake, cycles.receive, cycles.publish, cycles.settle],
            [turns; 4]
        );
        let idle = image.work().unwrap();
        assert!(idle.turns < first.turns, "{idle:?}");
    });
}
