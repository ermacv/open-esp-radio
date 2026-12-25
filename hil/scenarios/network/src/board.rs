//! The cases against a board over the HIL link, for each image that serves them.

use std::time::{Duration, Instant};

use crate::cases::{Burst, Datagrams, Leases, Pings, Stream};
use crate::{Case, Device, with_host};
use oer_hil_host_harness::{Cx, Failure, Group, Main, Scenario};
use oer_hil_services_ethernet::{Give, Given, Take, Taken, Work, Worked};
use oer_protocols_host_link_wire::Service as _;
use serde_json::json;

const CASES: [oer_hil_host_harness::Case; 5] = [
    oer_hil_host_harness::Case {
        name: "leases-an-address",
        run: leases,
    },
    oer_hil_host_harness::Case {
        name: "echoes-datagrams",
        run: datagrams,
    },
    oer_hil_host_harness::Case {
        name: "keeps-a-burst",
        run: burst,
    },
    oer_hil_host_harness::Case {
        name: "answers-pings",
        run: pings,
    },
    oer_hil_host_harness::Case {
        name: "echoes-a-stream",
        run: stream,
    },
];

/// Every request is answered at once, in the console's step.
const ANSWER: Duration = Duration::from_secs(2);

/// The program of scenario `name`: the five cases against `image`.
pub fn main(name: &'static str, image: &'static str) -> Main {
    let scenario = Scenario::new(name, image, &[oer_hil_services_ethernet::Request::KEYS]);
    oer_hil_host_harness::main(&scenario, &[Group::any(&CASES)])
}

/// The board, over the HIL link.
struct Board<'a, 'c> {
    cx: &'a mut Cx<'c>,
    begun: Instant,
}

impl Device for Board<'_, '_> {
    type Failure = Failure;

    fn give(&mut self, part: Give<'_>) -> Result<Given, Failure> {
        self.cx.call(part, ANSWER)
    }

    fn take<T>(&mut self, told: impl FnOnce(Taken<'_>) -> T) -> Result<T, Failure> {
        self.cx.call_told(Take, ANSWER, told)
    }

    fn work(&mut self) -> Result<Worked, Failure> {
        self.cx.call(Work, ANSWER)
    }

    fn now(&mut self) -> oer_portable_time_values::Instant {
        let micros = self.begun.elapsed().as_micros();
        oer_portable_time_values::Instant::from_micros(u64::try_from(micros).unwrap_or(u64::MAX))
    }

    fn rest(&mut self) {
        // Asking the device is the wait: a question takes a round trip.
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
    let mut board = Board {
        cx,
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
                "notices": worked.cycles.notices,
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
    on_the_board(cx, "burst", &Burst { datagrams: 10 })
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
