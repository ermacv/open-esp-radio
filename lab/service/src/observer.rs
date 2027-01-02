//! The radio that observes the air: an OpenWrt host of its own, which sends only as the second router
//! (`crate::second`).

use oer_host_os_process::Parent;
use oer_lab_capture::{
    channel::Ghz2_4Channel,
    monitor::{self, Kept},
    quote,
};
use oer_lab_model::Stand;
use oer_lab_records::router::{CAPTURE_OCTETS, CaptureWidth};
use oer_lab_router::ssh::{Remote as _, Ssh};

use crate::router::{Capture, TIME, beside_a_run};
use crate::service::OperationIo;

type Result<T> = std::result::Result<T, String>;

/// The way to the host that the stand file names, and shell that sets `phy` to its radio.
pub(crate) fn host(parent: Parent, stand: &Stand) -> Result<(Ssh, String)> {
    let observer = stand
        .air_observer
        .as_ref()
        .ok_or("the stand file names no [air_observer]")?;
    Ok((
        Ssh::new(parent, observer.ssh_target.expose())?,
        format!("phy={}", quote(&observer.phy)?),
    ))
}

/// Listen on `channel`, `width` wide, and give the first `octets` of each frame, until the client stops it.
pub(crate) fn listen(
    parent: Parent,
    stand: &Stand,
    (channel, width, octets): (u8, CaptureWidth, u16),
    io: &OperationIo,
) -> Result<serde_json::Value> {
    let on =
        Ghz2_4Channel::new(channel, monitor::width(width)).map_err(|error| error.to_string())?;
    beside_a_run(on, &io.air)?;
    let kept = Kept::new(octets).ok_or_else(|| {
        format!("{octets} octets of a frame do not hold its headers, {CAPTURE_OCTETS} do")
    })?;
    let (ssh, phy) = host(parent, stand)?;
    let radio = monitor::shell::Radio { phy, time: TIME };
    let mut host = monitor::shell::ShellHost::new(ssh, radio);
    let mut sink = Capture { io };
    let report = monitor::capture(&mut host, on, kept, &mut sink, &monitor::HostClock)?;
    serde_json::to_value(report).map_err(|error| error.to_string())
}

/// Its end state: it answers, serves nothing, and the interface of a capture of ours is gone.
pub(crate) fn settle(parent: Parent, stand: &Stand) -> Result<()> {
    let (mut ssh, _) = host(parent, stand)?;
    crate::second::ends(&mut oer_lab_laptop::shell::Shell::new(parent)?, &mut ssh)?;
    let ours = quote(monitor::INTERFACE)?;
    ssh.run(&format!(
        "if iw dev {ours} info >/dev/null 2>&1; then iw dev {ours} del; fi\n"
    ))
    .map(drop)
}
