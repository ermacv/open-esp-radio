//! The pings of the router and of the laptop to the station.

use std::net::Ipv4Addr;

use oer_hil_host_echo::traffic::came;
use oer_hil_host_harness::{Cx, Failure, Operation, check};
use oer_lab_records::laptop::LaptopOperation;
use oer_lab_records::router::{EchoCount, RouterOperation};

/// How many of a hundred pings of the laptop, a second apart, came back.
pub fn of_the_laptop(cx: &mut Cx<'_>, name: &str, address: Ipv4Addr) -> Result<usize, Failure> {
    let count = EchoCount::Hundred;
    let operation = Operation::Laptop {
        request: LaptopOperation::Ping { address, count },
    };
    came(cx.operate(name, operation)?, count.get()).map(|replies| replies.len())
}

/// Whether the device answers at all.
pub fn answers(cx: &mut Cx<'_>, name: &str, address: Ipv4Addr) -> Result<(), Failure> {
    let answered = pings(cx, name, address)?;
    cx.measure(name, serde_json::json!(answered));
    check(
        answered.len() >= 9,
        format!("{} of 10 pings came back", answered.len()),
    )
}

/// Ten pings of the router: the round trips of those that came back, in microseconds.
pub fn pings(cx: &mut Cx<'_>, name: &str, address: Ipv4Addr) -> Result<Vec<u64>, Failure> {
    let count = EchoCount::Ten;
    let operation = Operation::Router {
        request: RouterOperation::Ping { address, count },
    };
    came(cx.operate(name, operation)?, count.get())
}
