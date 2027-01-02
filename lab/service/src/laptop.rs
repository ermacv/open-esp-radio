//! The operations of the laptop's Wi-Fi radio, this host's own, by `oer-lab-laptop`.

use std::sync::atomic::Ordering;
use std::time::Duration;

use oer_host_os_process::Parent;
use oer_lab_capture::{
    channel::Ghz2_4Channel,
    monitor::{self, Kept},
};
use oer_lab_fixture::linux_net::state_dir;
use oer_lab_laptop::{radio::Radio, shell::Shell};
use oer_lab_model::Stand;
use oer_lab_records::{laptop::LaptopOperation, router::CAPTURE_OCTETS, station::StationJoined};
use oer_lab_station::client::Client;
use oer_lab_station::serve::Served;

use crate::router::{Capture, Membership, beside_a_run};
use crate::service::OperationIo;

type Result<T> = std::result::Result<T, String>;

/// The radio whose interface the stand file names.
fn radio(parent: Parent, stand: &Stand) -> Result<Radio<Shell>> {
    let interface = stand
        .local_station
        .as_ref()
        .and_then(|station| station.interface.as_ref())
        .ok_or("the stand file's [local_station] names no interface")?;
    let state = state_dir().map_err(|error| error.to_string())?;
    Radio::new(Shell::new(parent)?, interface.expose(), &state)
}

/// Whose rules a network of ours goes by.
pub(crate) fn country(stand: &Stand) -> Result<&str> {
    stand
        .local_station
        .as_ref()
        .and_then(|station| station.country.as_deref())
        .or_else(|| stand.legacy_bss.as_ref().map(|bss| bss.country.as_str()))
        .ok_or_else(|| {
            "the stand file names no country for a network of ours: [legacy_bss].country".to_owned()
        })
}

/// Run `operation` until its client stops it.
pub(crate) fn run(
    parent: Parent,
    operation: &LaptopOperation,
    stand: &Stand,
    io: &OperationIo,
) -> Result<serde_json::Value> {
    match operation {
        LaptopOperation::Listen {
            channel,
            width,
            octets,
        } => {
            let on = Ghz2_4Channel::new(*channel, monitor::width(*width))
                .map_err(|error| error.to_string())?;
            beside_a_run(on, &io.air)?;
            let kept = Kept::new(*octets).ok_or_else(|| {
                format!("{octets} octets of a frame do not hold its headers, {CAPTURE_OCTETS} do")
            })?;
            let mut radio = radio(parent, stand)?;
            radio.take()?;
            let mut sink = Capture { io };
            serde_json::to_value(monitor::capture(
                &mut radio.listener(),
                on,
                kept,
                &mut sink,
                &monitor::HostClock,
            )?)
        }
        LaptopOperation::Serve {
            ssid,
            passphrase,
            channel,
            network,
        } => {
            let served = Served::new(ssid, passphrase, *channel, *network, country(stand)?)?;
            let hostapd =
                oer_lab_fixture::hostapd::installed().map_err(|error| error.to_string())?;
            serde_json::to_value(radio(parent, stand)?.serve(
                &served,
                &hostapd,
                || io.output.ready(),
                || io.stop.load(Ordering::SeqCst),
            )?)
        }
        LaptopOperation::Join { profile } => {
            let client = Client::new(profile)?;
            let udhcpc = oer_lab_fixture::udhcpc::installed().map_err(|error| error.to_string())?;
            let mut member = Membership {
                io,
                stands: |_: &StationJoined| Ok(()),
            };
            serde_json::to_value(radio(parent, stand)?.join(&client, &udhcpc, &mut member)?)
        }
        LaptopOperation::Try { profile, seconds } => {
            if !(1..=60).contains(seconds) {
                return Err(format!("{seconds} s are not 1 to 60"));
            }
            serde_json::to_value(radio(parent, stand)?.try_to_join(
                &Client::new(profile)?,
                Duration::from_secs((*seconds).into()),
                || io.stop.load(Ordering::SeqCst),
            )?)
        }
        LaptopOperation::Ping { address, count } => {
            serde_json::to_value(radio(parent, stand)?.ping(*address, *count)?)
        }
    }
    .map_err(|error| error.to_string())
}

/// Mark the radio as the service's, for a lease that names it.
pub(crate) fn hold(parent: Parent, stand: &Stand) -> Result<()> {
    radio(parent, stand)?.hold()
}

/// Its end state.
pub(crate) fn settle(parent: Parent, stand: &Stand) -> Result<()> {
    radio(parent, stand)?.settle()
}
