//! The cases against a board over the HIL link, for each image that serves them.

use std::time::{Duration, Instant};

use crate::cases::{Burst, Datagrams, Leases, Pings, Stream};
use crate::{Case, Device, ON_THE_WAY, with_host};
use oer_hil_host_harness::{Cx, Failure, Group, Main, Scenario, Stream as Events};
use oer_hil_services_ethernet::{Frames, Give, Given, Opened, Part, Work, Worked};
use oer_protocols_host_link_wire::Service as _;
use serde_json::json;

const CASES: [oer_hil_host_harness::Case; 5] = [
    oer_hil_host_harness::Case {
        name: "leases-an-address",
        within: Duration::from_secs(60),
        run: leases,
    },
    oer_hil_host_harness::Case {
        name: "echoes-datagrams",
        within: Duration::from_secs(60),
        run: datagrams,
    },
    oer_hil_host_harness::Case {
        name: "keeps-a-burst",
        within: Duration::from_secs(60),
        run: burst,
    },
    oer_hil_host_harness::Case {
        name: "answers-pings",
        within: Duration::from_secs(60),
        run: pings,
    },
    oer_hil_host_harness::Case {
        name: "echoes-a-stream",
        within: Duration::from_secs(60),
        run: stream,
    },
];

/// Every request is answered at once, in the console's step.
const ANSWER: Duration = Duration::from_secs(2);
/// How long the host waits for a frame where nothing is under way.
const REST: Duration = Duration::from_millis(1);

/// The program of scenario `name`: the five cases against `image`.
pub fn main(name: &'static str, image: &'static str) -> Main {
    let scenario = Scenario::new(name, image, &[oer_hil_services_ethernet::Request::KEYS]);
    oer_hil_host_harness::main(&scenario, &[Group::any(&CASES)])
}

/// The board, over the HIL link.
struct Board<'a, 'c> {
    cx: &'a mut Cx<'c>,
    frames: Events<Frames>,
    /// How long the next look at the frames waits for one.
    within: Duration,
    begun: Instant,
}

impl Device for Board<'_, '_> {
    type Failure = Failure;

    fn give(&mut self, part: Give<'_>) -> Result<Given, Failure> {
        self.cx.call(part, ANSWER)
    }

    fn part<T>(&mut self, told: impl FnOnce(Part<'_>) -> T) -> Result<Option<T>, Failure> {
        let within = std::mem::replace(&mut self.within, Duration::ZERO);
        self.cx.next(&mut self.frames, within, told)
    }

    fn work(&mut self) -> Result<Worked, Failure> {
        self.cx.call(Work, ANSWER)
    }

    fn now(&mut self) -> oer_portable_time_values::Instant {
        let micros = self.begun.elapsed().as_micros();
        oer_portable_time_values::Instant::from_micros(u64::try_from(micros).unwrap_or(u64::MAX))
    }

    fn rest(&mut self) {
        self.within = REST;
    }

    fn broke(&self, what: String) -> Failure {
        Failure::Fail(what)
    }
}

/// Run `case` against the board, and record as `name`'s what the device's network
/// counted meanwhile.
fn on_the_board<'c, C, M>(cx: &mut Cx<'c>, name: &str, case: &C) -> Result<M, Failure>
where
    C: for<'a> Case<Board<'a, 'c>, Measured = M>,
{
    // What was counted before is another case's.
    let _before = cx.call(Work, ANSWER)?;
    let (Opened, frames) = cx.open(Frames, ON_THE_WAY, ANSWER)?;
    let mut board = Board {
        cx,
        frames,
        within: Duration::ZERO,
        begun: Instant::now(),
    };
    let measured = with_host(&mut board, case)?;
    let worked = cx.call(Work, ANSWER)?;
    cx.measure(
        format!("{name}/network"),
        json!({
            "turns": worked.turns,
            "walked": worked.walked,
            "told": worked.told,
            "materialised": worked.materialised,
            "cycles": {
                "intake": worked.cycles.intake,
                "returns": worked.cycles.returns,
                "receive": worked.cycles.receive,
                "publish": worked.cycles.publish,
                "settle": worked.cycles.settle,
                "waiting": worked.cycles.waiting,
            },
        }),
    );
    Ok(measured)
}

/// The round trips `took` as microseconds: the least, the middle and the most.
fn spread(took: &[oer_portable_time_values::Duration]) -> serde_json::Value {
    let mut micros: Vec<_> = took.iter().map(|took| took.as_micros()).collect();
    micros.sort_unstable();
    json!({
        "times": micros.len(),
        "least": micros.first(),
        "middle": micros.get(micros.len() / 2),
        "most": micros.last(),
    })
}

/// A device just started asks for an address, and gets it.
fn leases(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.reset()?;
    let took = on_the_board(cx, "lease", &Leases)?;
    cx.measure("lease/micros", json!(took.as_micros()));
    Ok(())
}

/// Datagrams from one octet to the largest that fits a frame.
fn datagrams(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let case = Datagrams {
        lengths: &[1, 64, 512, 1024, 1472],
        each: 20,
    };
    for trips in on_the_board(cx, "datagrams", &case)? {
        cx.measure(
            format!("datagrams/{}/micros", trips.length),
            spread(&trips.took),
        );
    }
    Ok(())
}

fn burst(cx: &mut Cx<'_>) -> Result<(), Failure> {
    // The credit comes back by halves of the window, so five answers at the least may be on their
    // way, and nine more have a place on the device.
    on_the_board(cx, "burst", &Burst { datagrams: 14 })
}

fn pings(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let case = Pings {
        lengths: &[0, 1, 56, 1472],
    };
    let took = on_the_board(cx, "pings", &case)?;
    cx.measure("pings/micros", spread(&took));
    Ok(())
}

/// More than the windows of both sides together, there and back.
fn stream(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let case = Stream { octets: 60_000 };
    let took = on_the_board(cx, "stream", &case)?;
    cx.measure("stream/micros", json!(took.as_micros()));
    Ok(())
}
