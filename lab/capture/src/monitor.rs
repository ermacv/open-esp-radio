//! A monitor capture on the router's radio, owned whole by its run: the
//! monitor interface it creates and the `tcpdump` process it starts.
//!
//! The capture never takes over what it did not create: an interface of
//! its name anywhere on the router, or any interface on the radio's PHY,
//! refuses the start before anything is changed. Once the interface is
//! created every ending goes through one teardown, whatever ended the run:
//! a partial start (the interface, its channel, the process or its readiness refused),
//! a cancellation (which a client's disconnect is, to the service), a
//! write error of the stream, or the process's own end. A cancelled capture goes on for
//! [`AFTER_STOP`] first: `tcpdump` takes frames from the kernel in blocks, a block goes up when
//! it is full or a second old, and the one open at its stop is lost. The teardown asks
//! the process to stop; drains its stream to the end within a bound (after
//! a cancellation into the sink, so the pcap's tail is kept; otherwise
//! discarding and counting); waits for its exit within a bound; stops the
//! stream's controlled reader (`stream.rs`: it waits in `poll` on its
//! source and a stop pipe, so the stop always ends it) and joins it;
//! removes the interface and reads the router back to confirm it is gone.
//! Each step is attempted whatever the one before returned, and each
//! result is kept. A capture succeeds only when it was cancelled, its
//! stream ended within the bound with nothing discarded, the process
//! exited with success, its reader ended without an error, the interface
//! is confirmed gone and its diagnostics were read whole. Every wait is bounded on an injected
//! [`Clock`]: the service uses the host's, tests drive their own.
//!
//! The pcap bytes go to the [`Sink`] alone; the process's diagnostics and
//! the run's ending go into the [`Report`] or the error, never into the
//! stream. Diagnostics that could not be read whole (a read error, an
//! unbounded or non-UTF-8 stderr, a panic of their reader) fail the
//! capture, with the prefix that was read.

use std::time::Duration;

mod stream;
pub use stream::{Clock, HostClock, Next, Observer, ReaderEvent, STREAM_DEPTH, Stream, Wait};

use oer_lab_records::router::{CaptureCounts, CaptureListened, CaptureReport, CaptureWidth};

use crate::{
    Result,
    channel::{ChannelWidth, Ghz2_4Channel, Tuned, describe, iw_width},
    quote,
    stderr::{Stderr, read_stderr},
};
use std::{
    io::Read,
    sync::{Arc, Mutex, PoisonError},
    thread::JoinHandle,
};

/// The interface the capture creates: no stand file names it.
pub const INTERFACE: &str = "oercap0";
/// How long `tcpdump` may take to report that it listens.
pub const READY: Duration = Duration::from_secs(10);
/// How long the process may take to exit after the stop request.
pub const EXIT: Duration = Duration::from_secs(10);
/// How long a capture goes on after its stop was asked: longer than the second after which
/// `tcpdump`'s kernel hands an open block up, so what came before the ask is in the stream.
///
/// SOURCE: the packet timeout of `tcpdump` 4.99, one second (`tcpdump.c`); on the stand's router a capture that was stopped at once had
/// lost five to twelve frames of a quiet channel, 2026-12-24.
pub const AFTER_STOP: Duration = Duration::from_millis(1_500);
/// How long one look at the stream waits before the cancellation is read
/// again.
pub const POLL: Duration = Duration::from_millis(100);

/// The router's interfaces as the capture needs them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Listing {
    /// The radio's PHY (`phyN`).
    pub phy: String,
    /// The interfaces on the radio's PHY.
    pub on_radio: Vec<String>,
    /// Every interface on the router.
    pub all: Vec<String>,
}

/// How much of each frame a capture keeps: its first octets, radiotap's header among them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Kept(u16);

impl Kept {
    /// The first `octets`; none for fewer than hold the headers
    /// ([`CAPTURE_OCTETS`](oer_lab_records::router::CAPTURE_OCTETS)).
    pub const fn new(octets: u16) -> Option<Self> {
        if octets < oer_lab_records::router::CAPTURE_OCTETS {
            None
        } else {
            Some(Self(octets))
        }
    }
}

/// `width` with the side of its secondary channel.
pub const fn width(width: CaptureWidth) -> ChannelWidth {
    match width {
        CaptureWidth::Ht20 => ChannelWidth::Mhz20,
        CaptureWidth::Ht40Above => ChannelWidth::Mhz40Above,
        CaptureWidth::Ht40Below => ChannelWidth::Mhz40Below,
    }
}

const fn recorded(width: ChannelWidth) -> CaptureWidth {
    match width {
        ChannelWidth::Mhz20 => CaptureWidth::Ht20,
        ChannelWidth::Mhz40Above => CaptureWidth::Ht40Above,
        ChannelWidth::Mhz40Below => CaptureWidth::Ht40Below,
    }
}

/// The capture process on the router.
pub trait Process {
    /// Wait until it listens on the interface, until `until`.
    fn ready<C: Clock>(&mut self, clock: &C, until: C::Instant) -> Result<()>;
    /// The next bytes of its pcap stream, waiting until `until`.
    fn next<C: Clock>(&mut self, clock: &C, until: C::Instant) -> Next;
    /// Ask it to exit.
    fn stop(&mut self) -> Result<()>;
    /// Wait for its exit until `until`, then close its stream and join the
    /// stream's reader, then confirm the process gone; how it ended. An
    /// exit other than success, a reader that failed or did not end, and a
    /// process still running are errors.
    fn wait_exit<C: Clock>(&mut self, clock: &C, until: C::Instant) -> Result<String>;
    /// Its diagnostics, bounded; complete only after `wait_exit`.
    fn diagnostics(&mut self) -> Diagnostics;
}

/// A process's diagnostics: the bounded text read, and why reading it
/// failed, if it did. A failure fails the capture; the text is kept.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Diagnostics {
    pub text: String,
    pub error: Option<String>,
}

/// A process's stderr, read on its own thread by [`read_stderr`]. The
/// lines read so far outlive a panic of that thread.
pub struct StderrReader {
    thread: JoinHandle<Stderr>,
    seen: Arc<Mutex<String>>,
}

impl StderrReader {
    /// Read `source` on a new thread, handing each line to `line`.
    pub fn spawn(
        source: impl Read + Send + 'static,
        mut line: impl FnMut(&str) + Send + 'static,
    ) -> Self {
        let seen = Arc::new(Mutex::new(String::new()));
        let kept = seen.clone();
        let thread = std::thread::spawn(move || {
            read_stderr(source, |text| {
                kept.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push_str(text);
                line(text);
            })
        });
        Self { thread, seen }
    }

    /// Join the reader once its source ended: its text, and its read error
    /// or its panic as the diagnostics' error.
    pub fn join(self) -> Diagnostics {
        match self.thread.join() {
            Ok(stderr) => Diagnostics {
                text: stderr.text,
                error: stderr.error,
            },
            Err(_) => Diagnostics {
                text: std::mem::take(
                    &mut *self.seen.lock().unwrap_or_else(PoisonError::into_inner),
                ),
                error: Some("the capture's stderr reader panicked".to_owned()),
            },
        }
    }
}

/// The router side of a capture.
pub trait Host {
    type Process: Process;
    fn listing(&mut self) -> Result<Listing>;
    /// Create `name` as a monitor on `phy`, still down.
    fn create(&mut self, phy: &str, name: &str) -> Result<()>;
    /// Turn IPv6 off on `name` alone, while it is down, and confirm it: the
    /// kernel then sends nothing of its own (an MLD report, a router
    /// solicitation) on it when it comes up.
    fn isolate(&mut self, name: &str) -> Result<()>;
    /// Bring `name` up on `channel`, and read back what the radio took.
    fn up(&mut self, name: &str, channel: Ghz2_4Channel) -> Result<Tuned>;
    /// Start capturing what `name` receives as pcap with radiotap headers,
    /// `kept` of each frame.
    fn start(&mut self, name: &str, kept: Kept) -> Result<Self::Process>;
    /// The time of the router's clock, which stamps the frames, since the epoch.
    fn time(&mut self) -> Result<Duration>;
    fn remove(&mut self, name: &str) -> Result<()>;
}

/// Where the pcap stream goes, and whether its reader cancelled.
pub trait Sink {
    /// The process listens: from now on the stream is the capture asked
    /// for. Called once, before the stream's first write after the
    /// readiness; never for a capture that did not become ready.
    fn ready(&mut self);
    /// Take all of `bytes`; an error stops the capture.
    fn write(&mut self, bytes: &[u8]) -> Result<()>;
    fn cancelled(&self) -> bool;
}

/// Why the stream ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Ended {
    Cancelled,
    WriteError(String),
    ProcessEnded,
    /// The router's clock was not read at the stop.
    Untimed(String),
}

/// What the drain after the stop request did.
#[derive(Debug, Default)]
struct Drain {
    /// Bytes taken into the sink after the stop.
    tail: u64,
    /// Bytes read and not written: the capture has a gap.
    discarded: u64,
    /// The stream ended within the bound.
    ended: bool,
    write_error: Option<String>,
}

impl Drain {
    fn clean(&self) -> bool {
        self.ended && self.discarded == 0 && self.write_error.is_none()
    }

    fn describe(&self) -> String {
        format!(
            "{} tail bytes kept, {} discarded, {}{}",
            self.tail,
            self.discarded,
            if self.ended {
                "the stream ended"
            } else {
                "the stream did not end within the bound"
            },
            self.write_error
                .as_ref()
                .map_or_else(String::new, |error| format!(
                    ", the tail's write failed: {error}"
                ))
        )
    }
}

/// Read the stream to its end within `EXIT`: into `sink` while it takes
/// the bytes, discarding and counting otherwise.
fn drain<C: Clock>(
    process: &mut impl Process,
    mut sink: Option<&mut dyn Sink>,
    clock: &C,
) -> Drain {
    let mut drain = Drain::default();
    let deadline = clock.after(clock.now(), EXIT);
    while clock.now() < deadline {
        match process.next(clock, deadline) {
            Next::Bytes(chunk) => {
                let length = chunk.len() as u64;
                let kept = match sink.as_mut() {
                    Some(sink) => match sink.write(&chunk) {
                        Ok(()) => true,
                        Err(error) => {
                            drain.write_error = Some(error);
                            false
                        }
                    },
                    None => false,
                };
                if kept {
                    drain.tail = drain.tail.saturating_add(length);
                } else {
                    sink = None;
                    drain.discarded = drain.discarded.saturating_add(length);
                }
            }
            Next::Idle => {}
            Next::Ended => {
                drain.ended = true;
                break;
            }
        }
    }
    drain
}

/// The teardown's results, each step's own.
struct Teardown {
    stop: Option<Result<()>>,
    drain: Option<Drain>,
    exit: Option<Result<String>>,
    removed: Result<()>,
    diagnostics: Diagnostics,
}

impl Teardown {
    fn clean(&self) -> bool {
        self.stop.as_ref().is_none_or(Result::is_ok)
            && self.drain.as_ref().is_none_or(Drain::clean)
            && self.exit.as_ref().is_none_or(Result::is_ok)
            && self.removed.is_ok()
            && self.diagnostics.error.is_none()
    }

    fn describe(&self) -> String {
        let step = |result: &Option<Result<()>>| match result {
            None => "not started".to_owned(),
            Some(Ok(())) => "done".to_owned(),
            Some(Err(error)) => error.clone(),
        };
        let exit = match &self.exit {
            None => "not started".to_owned(),
            Some(Ok(exit)) => exit.clone(),
            Some(Err(error)) => error.clone(),
        };
        format!(
            "stop: {}; drain: {}; exit: {exit}; interface removal: {}; diagnostics: {}{}",
            step(&self.stop),
            self.drain
                .as_ref()
                .map_or_else(|| "not started".to_owned(), Drain::describe),
            self.removed
                .as_ref()
                .map_or_else(Clone::clone, |()| "confirmed".to_owned()),
            self.diagnostics.text.trim(),
            self.diagnostics
                .error
                .as_ref()
                .map_or_else(String::new, |error| format!(
                    "; the diagnostics' read failed: {error}"
                ))
        )
    }
}

/// Stop `process` if there is one, drain its stream (into `sink` when
/// given), wait for it, remove the interface and confirm it gone: every
/// step whatever the others returned.
fn teardown<H: Host, C: Clock>(
    host: &mut H,
    process: Option<(&mut H::Process, Option<&mut dyn Sink>)>,
    clock: &C,
) -> Teardown {
    let (stop, drained, exit, diagnostics) = match process {
        None => (None, None, None, Diagnostics::default()),
        Some((process, sink)) => {
            let stop = process.stop();
            let drained = drain(process, sink, clock);
            let exit = process.wait_exit(clock, clock.after(clock.now(), EXIT));
            (Some(stop), Some(drained), Some(exit), process.diagnostics())
        }
    };
    let removal = host.remove(INTERFACE);
    let confirmed = host.listing().and_then(|listing| {
        if listing.all.iter().any(|name| name == INTERFACE) {
            Err(format!("{INTERFACE} is still on the router"))
        } else {
            Ok(())
        }
    });
    let removed = match (removal, confirmed) {
        (_, Ok(())) => Ok(()),
        (Ok(()), Err(error)) => Err(error),
        (Err(removal), Err(error)) => Err(format!("{removal}; {error}")),
    };
    Teardown {
        stop,
        drain: drained,
        exit,
        removed,
        diagnostics,
    }
}

/// Let the stream go on into `sink` for [`AFTER_STOP`] after its stop was asked, `bytes` the
/// octets taken: how it ended then.
fn go_on<C: Clock>(
    process: &mut impl Process,
    sink: &mut impl Sink,
    clock: &C,
    bytes: &mut u64,
) -> Ended {
    let until = clock.after(clock.now(), AFTER_STOP);
    while clock.now() < until {
        match process.next(clock, until) {
            Next::Bytes(chunk) => {
                if let Err(error) = sink.write(&chunk) {
                    return Ended::WriteError(error);
                }
                *bytes = bytes.saturating_add(chunk.len() as u64);
            }
            Next::Idle => {}
            Next::Ended => return Ended::ProcessEnded,
        }
    }
    Ended::Cancelled
}

/// The three counts that `tcpdump` prints at its end, from its `diagnostics`.
fn counts(diagnostics: &str) -> Result<CaptureCounts> {
    let count = |what: &str| {
        diagnostics
            .lines()
            .find_map(|line| {
                let (number, rest) = line.trim().split_once(' ')?;
                let rest = rest.strip_prefix("packet")?;
                (rest.strip_prefix('s').unwrap_or(rest).trim() == what)
                    .then(|| number.parse::<u64>().ok())
                    .flatten()
            })
            .ok_or_else(|| format!("tcpdump did not say how many frames were {what}"))
    };
    Ok(CaptureCounts {
        captured: count("captured")?,
        received: count("received by filter")?,
        dropped: count("dropped by kernel")?,
    })
}

/// Capture `kept` of each frame on the radio's `channel` into `sink` until it cancels; every
/// wait is bounded on `clock`.
///
/// # Errors
/// A refused start before anything changed; otherwise the stream's ending
/// together with every teardown step's result.
pub fn capture<H: Host, S: Sink, C: Clock>(
    host: &mut H,
    channel: Ghz2_4Channel,
    kept: Kept,
    sink: &mut S,
    clock: &C,
) -> Result<CaptureReport> {
    let listing = host.listing()?;
    if listing.all.iter().any(|name| name == INTERFACE) {
        return Err(format!(
            "an interface {INTERFACE} already exists on the router; the capture does not take \
             it over"
        ));
    }
    if !listing.on_radio.is_empty() {
        return Err(format!(
            "the radio's PHY already has interfaces ({}); a capture creates its monitor only on \
             an idle radio",
            listing.on_radio.join(", ")
        ));
    }
    // From here the interface is the capture's: it was absent. Each step
    // before the process exists ends, when refused, by the teardown of the
    // interface alone.
    for step in 0..3 {
        let (refusal, done) = match step {
            0 => (
                "the monitor was not created",
                host.create(&listing.phy, INTERFACE),
            ),
            1 => (
                "IPv6 was not turned off on the monitor",
                host.isolate(INTERFACE),
            ),
            _ => (
                "the monitor did not come up on its channel",
                host.up(INTERFACE, channel).and_then(|on| {
                    if on == Tuned::On(channel) {
                        Ok(())
                    } else {
                        Err(format!(
                            "asked for {}, the radio is {on:?}",
                            describe(channel)
                        ))
                    }
                }),
            ),
        };
        if let Err(error) = done {
            let teardown = teardown(host, None, clock);
            return Err(format!("{refusal}: {error}; {}", teardown.describe()));
        }
    }
    let mut process = match host.start(INTERFACE, kept) {
        Ok(process) => process,
        Err(error) => {
            let teardown = teardown(host, None, clock);
            return Err(format!(
                "the capture did not start: {error}; {}",
                teardown.describe()
            ));
        }
    };
    if let Err(error) = process.ready(clock, clock.after(clock.now(), READY)) {
        let teardown = teardown(host, Some((&mut process, None)), clock);
        return Err(format!(
            "the capture did not become ready: {error}; {}",
            teardown.describe()
        ));
    }
    let from = match host.time() {
        Ok(from) => from,
        Err(error) => {
            let teardown = teardown(host, Some((&mut process, None)), clock);
            return Err(format!(
                "the router's clock was not read: {error}; {}",
                teardown.describe()
            ));
        }
    };
    sink.ready();
    let mut bytes = 0u64;
    let ended = loop {
        if sink.cancelled() {
            break Ended::Cancelled;
        }
        match process.next(clock, clock.after(clock.now(), POLL)) {
            Next::Bytes(chunk) => {
                if let Err(error) = sink.write(&chunk) {
                    break Ended::WriteError(error);
                }
                bytes = bytes.saturating_add(chunk.len() as u64);
            }
            Next::Idle => {}
            Next::Ended => break Ended::ProcessEnded,
        }
    };
    let mut until = from;
    let ended = match ended {
        Ended::Cancelled => match host.time() {
            Ok(time) => {
                until = time;
                go_on(&mut process, sink, clock, &mut bytes)
            }
            Err(error) => Ended::Untimed(error),
        },
        ended => ended,
    };
    // After a cancellation the tail goes on into the sink; after a write
    // error or the process's own end there is nothing to keep it for.
    let keep: Option<&mut dyn Sink> = match ended {
        Ended::Cancelled => Some(sink),
        Ended::WriteError(_) | Ended::ProcessEnded | Ended::Untimed(_) => None,
    };
    let teardown = teardown(host, Some((&mut process, keep)), clock);
    let tail = teardown.drain.as_ref().map_or(0, |drain| drain.tail);
    let bytes = bytes.saturating_add(tail);
    match (&ended, teardown.clean(), &teardown.exit) {
        (Ended::Cancelled, true, Some(Ok(exit))) => Ok(CaptureReport {
            interface: INTERFACE.to_owned(),
            channel: channel.primary(),
            width: recorded(channel.width()),
            centre_mhz: channel.center_frequency().mhz(),
            octets: kept.0,
            listened: CaptureListened { from, until },
            went_on_ms: u64::try_from(AFTER_STOP.as_millis()).unwrap_or(u64::MAX),
            bytes,
            counts: counts(&teardown.diagnostics.text)?,
            exit: exit.clone(),
            diagnostics: teardown.diagnostics.text,
        }),
        _ => Err(format!(
            "the capture ended: {}; {bytes} bytes; {}",
            match &ended {
                Ended::Cancelled => "cancelled".to_owned(),
                Ended::WriteError(error) => format!("the stream's write failed: {error}"),
                Ended::ProcessEnded => "the capture process ended by itself".to_owned(),
                Ended::Untimed(error) => format!("the router's clock was not read: {error}"),
            },
            teardown.describe()
        )),
    }
}

/// Create the monitor `name` on `phy`; it stays down.
fn create_script(phy: &str, name: &str) -> Result<String> {
    Ok(format!(
        "set -e\niw phy {} interface add {} type monitor\n",
        quote(phy)?,
        quote(name)?
    ))
}

/// Turn IPv6 off on the down monitor `name` through its own sysctl, and
/// read it back: no global setting and no other interface changes. A
/// kernel without that file refuses the capture.
fn isolate_script(name: &str) -> Result<String> {
    let file = quote(&format!("/proc/sys/net/ipv6/conf/{name}/disable_ipv6"))?;
    Ok(format!(
        "set -e\necho 1 > {file}\n[ \"$(cat {file})\" = 1 ]\n"
    ))
}

/// Bring the monitor `name` up, tune it to `channel` at its width, and print the line of what
/// the radio is on.
fn up_script(name: &str, channel: Ghz2_4Channel) -> Result<String> {
    let name = quote(name)?;
    Ok(format!(
        "set -e\nip link set {name} up\niw dev {name} set channel {} {}\n\
         iw dev {name} info | grep '^[[:space:]]*channel '\n",
        channel.primary(),
        iw_width(channel)
    ))
}

/// What the radio is on, of the line that [`up_script`] prints.
fn tuned(line: &str) -> Result<Tuned> {
    line.trim()
        .strip_prefix("channel ")
        .and_then(Tuned::read)
        .ok_or_else(|| "the radio's channel line is unreadable".to_owned())
}

/// The capture's process: the shell prints its PID, which `exec` gives
/// `tcpdump`, so the stop signals that process and no other.
///
/// `-Q in` sets the capture direction, libpcap's
/// `pcap_setdirection(PCAP_D_IN)`. On Linux libpcap drops a packet whose
/// packet-socket type is `PACKET_OUTGOING` (`pcap-linux.c`,
/// `linux_check_direction`): the copies of what the host's own stack
/// sends through the interface, such as an MLDv2 report of an interface
/// coming up with IPv6 on. A
/// direction tcpdump cannot set ends it before its listening line, so the
/// start is refused before its readiness. `-Q in` does not remove every
/// copy of a transmitted frame: mac80211 delivers the frames a radio
/// transmitted to its monitor interfaces with their TX status, as received
/// packets of type `PACKET_OTHERHOST` (`net/mac80211/status.c`,
/// `ieee80211_tx_monitor`), and those stay in the capture.
fn capture_script(name: &str, Kept(octets): Kept) -> Result<String> {
    Ok(format!(
        "echo \"oer-capture-pid $$\" >&2\n\
         exec tcpdump -i {} -Q in -y IEEE802_11_RADIO -s {octets} -U -w -\n",
        quote(name)?
    ))
}

/// The time that [`Radio::time`]'s script prints.
fn time(line: &str) -> Result<Duration> {
    line.trim()
        .split_once(' ')
        .and_then(|(seconds, nanos)| {
            Some(Duration::new(
                seconds.parse().ok()?,
                nanos.parse().ok().filter(|nanos| *nanos < 1_000_000_000)?,
            ))
        })
        .ok_or_else(|| "the router's time is unreadable".to_owned())
}

/// Whether a trimmed stderr line of `tcpdump` says it listens: tcpdump
/// 4.99 writes `tcpdump: listening on <interface>, link-type …` (its
/// program name first); the bare form is accepted too.
fn announces_listening(line: &str) -> bool {
    line.strip_prefix("tcpdump: ")
        .unwrap_or(line)
        .starts_with("listening on ")
}

/// Read a listing: the radio's PHY name, its index, then `iw dev`.
///
/// # Errors
/// A listing that does not have that shape.
pub fn parse_listing(text: &str) -> Result<Listing> {
    let mut lines = text.lines();
    let phy = lines
        .next()
        .map(str::trim)
        .filter(|phy| phy.starts_with("phy"))
        .ok_or("the router named no PHY for its radio")?
        .to_owned();
    let index: u32 = lines
        .next()
        .and_then(|index| index.trim().parse().ok())
        .ok_or("the router named no PHY index for its radio")?;
    let mut current = None;
    let mut on_radio = Vec::new();
    let mut all = Vec::new();
    for line in lines.map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(number) = line.strip_prefix("phy#") {
            current = Some(
                number
                    .parse::<u32>()
                    .map_err(|_| format!("`iw dev` printed an unknown PHY `{line}`"))?,
            );
        } else if let Some(name) = line.strip_prefix("Interface ") {
            let name = name.trim().to_owned();
            match current {
                Some(phy) if phy == index => on_radio.push(name.clone()),
                Some(_) => {}
                None => return Err(format!("`iw dev` listed {name} under no PHY")),
            }
            all.push(name);
        } else if current.is_none() {
            return Err(format!("`iw dev` printed `{line}` before any PHY"));
        } else {
            // A line of an interface: its channel, its type.
        }
    }
    Ok(Listing { phy, on_radio, all })
}

/// A radio of a machine whose shell this reaches.
pub mod shell {
    use super::{
        Clock, Diagnostics, Ghz2_4Channel, Host, Kept, Listing, Next, Process, StderrReader,
        Stream, Tuned, Wait, parse_listing,
    };
    use crate::{Machine, Result, quote};
    use std::{
        sync::{Arc, Mutex, PoisonError, mpsc},
        time::Duration,
    };

    /// What the shells of two machines do in two ways.
    pub struct Radio {
        /// Shell that sets `phy` to the radio's PHY (`phyN`).
        pub phy: String,
        /// The script that prints the machine's time since the epoch, seconds and nanoseconds.
        pub time: &'static str,
    }

    /// `radio` of `machine`.
    pub struct ShellHost<M> {
        machine: M,
        radio: Radio,
    }

    impl<M: Machine> ShellHost<M> {
        pub const fn new(machine: M, radio: Radio) -> Self {
            Self { machine, radio }
        }
    }

    impl<M: Machine> Host for ShellHost<M> {
        type Process = ShellProcess<M>;

        fn listing(&mut self) -> Result<Listing> {
            parse_listing(&self.machine.run(&format!(
                "set -e\n{}\necho \"$phy\"\n\
                 cat \"/sys/class/ieee80211/$phy/index\"\niw dev\n",
                self.radio.phy
            ))?)
        }

        fn create(&mut self, phy: &str, name: &str) -> Result<()> {
            self.machine.run(&super::create_script(phy, name)?)?;
            Ok(())
        }

        fn isolate(&mut self, name: &str) -> Result<()> {
            self.machine.run(&super::isolate_script(name)?)?;
            Ok(())
        }

        fn up(&mut self, name: &str, channel: Ghz2_4Channel) -> Result<Tuned> {
            super::tuned(&self.machine.run(&super::up_script(name, channel)?)?)
        }

        fn start(&mut self, name: &str, kept: Kept) -> Result<ShellProcess<M>> {
            ShellProcess::start(self.machine.another(), &super::capture_script(name, kept)?)
        }

        fn time(&mut self) -> Result<Duration> {
            super::time(&self.machine.run(self.radio.time)?)
        }

        fn remove(&mut self, name: &str) -> Result<()> {
            self.machine
                .run(&format!("iw dev {} del\n", quote(name)?))?;
            Ok(())
        }
    }

    /// `tcpdump` on the machine, its stream read by a [`Stream`].
    pub struct ShellProcess<M> {
        machine: M,
        child: oer_host_os_process::owned::Child,
        stream: Stream,
        ready: mpsc::Receiver<()>,
        pid: Arc<Mutex<Option<u32>>>,
        stderr: Option<StderrReader>,
        diagnostics: Diagnostics,
    }

    /// One line of the capture's stderr: the shell's PID line names the
    /// process; tcpdump's listening line is its readiness.
    pub(super) fn observe(line: &str, pid: &Mutex<Option<u32>>, announce: &mpsc::SyncSender<()>) {
        let line = line.trim();
        if let Some(number) = line.strip_prefix("oer-capture-pid ") {
            *pid.lock().unwrap_or_else(PoisonError::into_inner) = number.trim().parse().ok();
        } else if super::announces_listening(line) {
            let _ = announce.try_send(());
        } else {
            // Of what else it says the diagnostics keep the text.
        }
    }

    impl<M: Machine> ShellProcess<M> {
        fn start(machine: M, script: &str) -> Result<Self> {
            let mut child = machine.start(script)?;
            let stdout = child.take_stdout().ok_or("the capture has no stdout")?;
            let stderr = child.take_stderr().ok_or("the capture has no stderr")?;
            let stream = Stream::spawn(stdout, ())?;
            let pid = Arc::new(Mutex::new(None));
            let (announce, ready) = mpsc::sync_channel(1);
            let seen = pid.clone();
            let stderr = StderrReader::spawn(stderr, move |line| observe(line, &seen, &announce));
            Ok(Self {
                machine,
                child,
                stream,
                ready,
                pid,
                stderr: Some(stderr),
                diagnostics: Diagnostics::default(),
            })
        }

        fn pid(&self) -> Option<u32> {
            *self.pid.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }

    impl<M: Machine> Process for ShellProcess<M> {
        fn ready<C: Clock>(&mut self, clock: &C, until: C::Instant) -> Result<()> {
            match clock.recv(&self.ready, until) {
                Wait::Message(()) => Ok(()),
                Wait::Timeout | Wait::Disconnected => {
                    Err("tcpdump did not report that it listens".into())
                }
            }
        }

        fn next<C: Clock>(&mut self, clock: &C, until: C::Instant) -> Next {
            self.stream.next(clock, until)
        }

        fn stop(&mut self) -> Result<()> {
            let pid = self.pid().ok_or("the capture never named its process")?;
            self.machine
                .run(&format!("kill -TERM {pid} 2>/dev/null || true\n"))?;
            Ok(())
        }

        fn wait_exit<C: Clock>(&mut self, clock: &C, until: C::Instant) -> Result<String> {
            let within = clock.remaining(until);
            let waited = self
                .child
                .wait_until(oer_host_os_process::deadline::Deadline::after(
                    std::time::Instant::now(),
                    within,
                ));
            if waited.is_err() {
                let _ = self.child.stop();
            }
            // The stream stops its reader whatever the source does.
            let read = self.stream.close(clock, until);
            // Its read error or panic fails the capture, after every step.
            if let Some(stderr) = self.stderr.take() {
                self.diagnostics = stderr.join();
            }
            // Gone on the machine too, whatever the local side saw.
            let gone = match self.pid() {
                None => Err("the capture never named its process".to_owned()),
                Some(pid) => self
                    .machine
                    .run(&format!(
                        "if kill -0 {pid} 2>/dev/null; then kill -KILL {pid}; sleep 1; \
                         ! kill -0 {pid} 2>/dev/null; fi\n"
                    ))
                    .map(|_| ()),
            };
            let exit = match waited {
                Ok(status) if status.success() => Ok(format!("exited ({status})")),
                Ok(status) => Err(format!("the capture exited with {status}")),
                Err(error) => Err(format!(
                    "the local side did not end within {} s ({error})",
                    within.as_secs()
                )),
            };
            match (exit, read, gone) {
                (Ok(exit), Ok(bytes), Ok(())) => Ok(format!("{exit}, {bytes} bytes read")),
                (exit, read, gone) => Err(format!(
                    "exit: {}; reader: {}; on the machine: {}",
                    exit.unwrap_or_else(|e| e),
                    read.map_or_else(|e| e, |bytes| format!("{bytes} bytes read")),
                    gone.map_or_else(|e| format!("may still run: {e}"), |()| "gone".to_owned())
                )),
            }
        }

        fn diagnostics(&mut self) -> Diagnostics {
            self.diagnostics.clone()
        }
    }
}

#[cfg(test)]
mod tests;
