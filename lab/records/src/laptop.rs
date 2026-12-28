//! The operations a client asks of the Wi-Fi radio of the laboratory's laptop, through the LAB
//! service's protocol.

use serde::{Deserialize, Serialize};

use crate::router::CaptureWidth;

/// One operation on the laptop's radio.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "laptop", rename_all = "kebab-case", deny_unknown_fields)]
pub enum LaptopOperation {
    /// Listen as the router's [`MonitorCapture`] does, by the same words: on `channel`, `width` wide, which lies in a
    /// range of the air that a lease claims, the first `octets` of each frame. The output is the pcap stream alone,
    /// and the client hears `Ready` once it listens. Result: a [`CaptureReport`].
    ///
    /// It shows that a frame was sent, and never that none was: beside the router's radio, which heard all of
    /// 480 frames of 40 MHz twice, it missed 11 and 72.
    ///
    /// SOURCE: the stand, 2026-12-28, runs `radio-pair-1798425746574538306` and `radio-pair-1798450593601843147`.
    ///
    /// [`MonitorCapture`]: crate::router::RouterOperation::MonitorCapture
    /// [`CaptureReport`]: crate::router::CaptureReport
    Listen {
        channel: u8,
        width: CaptureWidth,
        octets: u16,
    },
}
