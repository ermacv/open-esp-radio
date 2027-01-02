//! The image's own composition in memory, with the scenario's host on the other
//! end of its wire: what the board runs, without the board.

use core::future::Future;
use core::pin::{Pin, pin};
use core::task::{Context, Poll, Waker};
use std::boxed::Box;
use std::collections::VecDeque;
use std::string::String;
use std::vec::Vec;

use oer::network::core::{ImageNetwork, NetworkClaim};
use oer::network::runtime::{Reading, ReadingClock, Said};
use oer_hil_echo::place::Ends;
use oer_hil_scenarios_network::cases::{Burst, Datagrams, Leases, Pings, Stream, Vanishes};
use oer_hil_scenarios_network::{Case, Device, ON_THE_WAY, with_host, with_host_of};
use oer_hil_services_ethernet::{
    Carrier, Commander as _, Frames, Give, Given, Observer as _, Part, Work, Worked,
};
use oer_portable_memory_placement::zeroed::zeroed;
use oer_portable_memory_placement::{Rights, Test};
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, Instant};

use crate::cable::Cable;
use crate::channel::{Channel, Notify};
use crate::echo;
use crate::place::{Made, Places, network};
use crate::port::HostPort;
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

/// The image's tasks beside its console's, polled by the test.
struct InMemory<'a> {
    carrier: Carrier<Host<Notify, Notify>>,
    /// The parts that came and that the host did not look at, and how many more may.
    came: VecDeque<Vec<u8>>,
    credit: u16,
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
            self.tell();
        }
    }

    /// A new host opens the stream of frames.
    fn open(&mut self) {
        let _opened = self.carrier.frames(Frames);
        self.came.clear();
        self.credit = ON_THE_WAY.get();
    }

    /// What the console says of the frames: a part while there is credit.
    fn tell(&mut self) {
        let mut cx = Context::from_waker(Waker::noop());
        while self.credit > 0 && self.carrier.poll_part(&mut cx).is_ready() {
            let Some(part) = self.carrier.next_part() else {
                break;
            };
            self.came.push_back(postcard::to_stdvec(&part).unwrap());
            self.credit -= 1;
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

    fn give(&mut self, part: Give<'_>) -> Result<Given, String> {
        let given = self.carrier.give(part);
        self.run();
        Ok(given)
    }

    fn part<T>(&mut self, told: impl FnOnce(Part<'_>) -> T) -> Result<Option<T>, String> {
        self.run();
        let Some(part) = self.came.pop_front() else {
            return Ok(None);
        };
        self.credit += 1;
        Ok(Some(told(postcard::from_bytes(&part).unwrap())))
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
    in_memory_with(
        async |tcp, clock| oer_hil_echo::echo::streams(tcp, clock).await,
        test,
    )
}

/// Run `test` with the image's composition, and `streams` for its echo of streams.
fn in_memory_with<R>(
    streams: impl AsyncFnOnce(&mut Tcp, &'static VirtualClock),
    test: impl FnOnce(&mut InMemory<'_>) -> R,
) -> R {
    let wire: &'static mut Cable = Box::leak(Box::new(Cable::empty()));
    let counted: &'static mut Channel<Work, Worked, 1> = Box::leak(Box::new(Channel::empty()));
    let (host, port) = wire.split();
    let (host, port) = (host.here(), port.here());
    let (asks, asked) = counted.split();
    let (asks, asked) = (asks.here(), asked.here());
    let clock: &'static VirtualClock = Box::leak(Box::new(VirtualClock::new()));
    let carrier = Carrier::new(Host(host));
    let asks = Asks(asks);

    // The boot's zeroes, as the image has them.
    let place: &'static mut Places<
        ImageNetwork<Test<ThisImage>>,
        HostPort<Notify, Notify>,
        Ticking,
    > = Box::leak(Box::new(zeroed()));
    let (right, _rights) = Rights::<Test<ThisImage>>::of_a_test().next();
    let right = NetworkClaim::of(right);
    let mut port = HostPort::new(port);
    let (
        Made {
            mut service, ends, ..
        },
        counts,
    ) = network(right, place, Ticking(0), 7);
    let Ends { mut udp, mut tcp } = ends;
    let serve = pin!(async move {
        service.run(&mut port, clock, &mut ()).await;
    });
    let echoes = pin!(async move {
        echo::until_the_network_ends(
            pin!(oer_hil_echo::echo::datagrams(&mut udp)),
            pin!(streams(&mut tcp, clock)),
            pin!(echo::work(asked, counts)),
        )
        .await;
    });
    let mut image = InMemory {
        carrier,
        came: VecDeque::new(),
        credit: 0,
        asks,
        tasks: [serve, echoes],
        clock,
    };
    image.open();
    test(&mut image)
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

/// Seventeen datagrams before any answer is taken: eight answers may be on their way, and the last
/// has its place on the wire until the next look, which has room for three beside it; the socket
/// has room for four commands, and two blocks are left.
#[test]
fn the_image_keeps_a_burst() {
    passes(&Burst { datagrams: 17 });
}

/// The scenario tells a wrong octet from a right one.
#[test]
fn a_stream_that_comes_back_otherwise_fails_the_case() {
    let wrong = async |tcp: &mut Tcp, _: &'static VirtualClock| {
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
            image.open();
            with_host(image, &Stream { octets: 5000 }).unwrap();
        }
    });
}

/// A host that is gone without a word keeps the one seat for as long as it may be idle, and the
/// next has it then.
#[test]
fn a_host_that_vanished_leaves_its_seat_to_the_next() {
    in_memory(|image| {
        with_host(image, &Leases).unwrap();
        image.open();
        // Another port than the next one's, whose first segment would end the connection.
        with_host_of([1, 2], image, &Vanishes).unwrap();
        // Nothing of ours is on its way to it, so TCP has nothing to miss.
        let most = oer_hil_echo::echo::IDLE
            .checked_sub(Duration::from_secs(25))
            .unwrap();
        image.clock.advance(most).unwrap();
        image.run();
        image.open();
        with_host(image, &Stream { octets: 5000 }).unwrap_err();
        image.clock.advance(Duration::from_secs(25)).unwrap();
        image.run();
        image.open();
        with_host(image, &Stream { octets: 5000 }).unwrap();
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
