//! The stand's router as an ear: its radio in monitor mode beside the boards.

use std::time::Duration;

use oer_hil_host_harness::{Cause, Cx, Failure, Need, Operating, Operation};
use oer_lab_records::{
    claims::spectrum::{self, Emits},
    laptop::LaptopOperation,
    readiness::{LAPTOP, ROUTER},
    router::{CAPTURE_OCTETS, CaptureReport, CaptureWidth, RouterOperation},
};
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

/// How long the router may take to listen, and to end (`oer-lab-capture`, `monitor`).
const READY: Duration = Duration::from_secs(30);
const END: Duration = Duration::from_secs(40);

/// What a case with the ear leases: the router, whose radio listens for the boards alone, and their `channel`.
pub(crate) const fn needs(channel: Ghz2_4Channel) -> [Need; 2] {
    [
        Need::Exclusive(ROUTER),
        Need::Air {
            channel,
            need: spectrum::Need::Strict,
            emits: Emits::Normal,
        },
    ]
}

/// It listens on `channel` from here on; what it hears goes to the run's `file`.
pub(crate) fn listens(
    cx: &mut Cx<'_>,
    file: &str,
    channel: Ghz2_4Channel,
) -> Result<Operating, Failure> {
    let request = RouterOperation::MonitorCapture {
        channel: channel.primary(),
        width: match channel.width() {
            ChannelWidth::Mhz20 => CaptureWidth::Ht20,
            ChannelWidth::Mhz40Above => CaptureWidth::Ht40Above,
            ChannelWidth::Mhz40Below => CaptureWidth::Ht40Below,
        },
        octets: CAPTURE_OCTETS,
    };
    let listening = cx.operate(file, Operation::Router { request })?;
    listening.ready(READY)?;
    Ok(listening)
}

/// What a case with the laptop as the ear leases: its radio tells of an HE PPDU all that is asked here.
pub(crate) const fn needs_the_laptop(channel: Ghz2_4Channel) -> [Need; 2] {
    let [_, air] = needs(channel);
    [Need::Exclusive(LAPTOP), air]
}

/// The laptop listens on `channel`, 20 MHz wide, from here on; what it hears goes to the run's `file`.
pub(crate) fn the_laptop_listens(
    cx: &mut Cx<'_>,
    file: &str,
    channel: Ghz2_4Channel,
) -> Result<Operating, Failure> {
    let request = LaptopOperation::Listen {
        channel: channel.primary(),
        width: CaptureWidth::Ht20,
        octets: CAPTURE_OCTETS,
    };
    let listening = cx.operate(file, Operation::Laptop { request })?;
    listening.ready(READY)?;
    Ok(listening)
}

/// It listens no more: what it heard, and its own account of it.
pub(crate) fn heard(listening: Operating) -> Result<(Vec<u8>, CaptureReport), Failure> {
    let given = listening.end(END)?;
    let report = serde_json::from_value::<CaptureReport>(given.result).map_err(|error| {
        Failure::NotJudged(Cause::Stand, format!("the capture's report: {error}"))
    })?;
    let file = std::fs::read(&given.file).map_err(|error| {
        Failure::NotJudged(Cause::Stand, format!("{}: {error}", given.file.display()))
    })?;
    Ok((file, report))
}
