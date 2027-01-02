//! Bounded, memory-only SSH observers, including a readiness barrier for
//! tcpdump. Dropping an observer stops its owned SSH process group.

use std::{
    io::{BufRead, BufReader, Read},
    sync::mpsc,
    thread::JoinHandle,
    time::Duration,
};

use oer_host_os_process::owned::Child;
use oer_lab_records::router::EchoCount;

use oer_lab_capture::{
    quote,
    stderr::{Stderr, read_stderr},
};

use crate::{
    mac::Mac,
    ssh::{CommandObservation, Result, Ssh},
};

/// What the capture may last beyond the series it sees: a peer's own, which
/// starts after it.
const SPARE: Duration = Duration::from_secs(25);

/// The frames of a series: each request and its reply.
fn frames(count: EchoCount) -> usize {
    usize::from(count.get()).saturating_mul(2)
}

pub struct Capture {
    child: Child,
    output: Option<JoinHandle<Result<String>>>,
    diagnostics: Option<JoinHandle<(bool, Stderr)>>,
    count: EchoCount,
    command: Option<CommandObservation>,
}

fn bounded(reader: impl Read, limit: usize) -> Result<String> {
    let mut bytes = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read router observation")?;
    if bytes.len() > limit {
        return Err("router observation exceeded memory bound".to_owned());
    }
    String::from_utf8(bytes).map_err(|_| "router observation is not UTF-8".to_owned())
}

impl Capture {
    /// Observe peer-originated requests and the DUT stack's ordinary echo replies.
    pub fn start_peer(
        ssh: &Ssh,
        interface: &str,
        address: std::net::Ipv4Addr,
        count: EchoCount,
    ) -> Result<Self> {
        if !super::usable_address(address) {
            return Err("unusable capture address".to_owned());
        }
        let script = format!(
            "exec timeout {} tcpdump -n -tt -l -c {} -i {} {}",
            oer_lab_station::ping::series(count, SPARE).as_secs(),
            frames(count),
            quote(interface)?,
            quote(&format!("icmp and host {address}"))?
        );
        let mut child = ssh.start(&script)?;
        let stdout = child.take_stdout().ok_or("capture has no stdout")?;
        let stderr = child.take_stderr().ok_or("capture has no stderr")?;
        let (ready, readiness) = mpsc::sync_channel(1);
        let output = std::thread::spawn(move || bounded(stdout, 128 * 1024));
        let diagnostics = std::thread::spawn(move || {
            let mut listening = false;
            let mut dropped = false;
            let diagnostics = read_stderr(stderr, |line| {
                let line = line.trim_end();
                if line.starts_with("listening on ") {
                    listening = true;
                    let _ = ready.try_send(());
                } else if line.ends_with(" packets dropped by kernel") {
                    dropped |= !line.starts_with("0 ");
                } else if !line.starts_with("tcpdump: verbose output suppressed")
                    && !line.ends_with(" packets captured")
                    && !line.ends_with(" packets received by filter")
                    && !line.trim().is_empty()
                {
                    dropped = true;
                }
            });
            (
                listening && !dropped && diagnostics.error.is_none(),
                diagnostics,
            )
        });
        let capture = Self {
            child,
            output: Some(output),
            diagnostics: Some(diagnostics),
            count,
            command: Some(ssh.observe(&script)),
        };
        if readiness.recv_timeout(Duration::from_secs(10)).is_err() {
            // Finish the owned process and retain its actual stderr even when
            // tcpdump never announced readiness.
            let _ = capture.finish();
            return Err("router capture did not become ready".into());
        }
        Ok(capture)
    }

    pub fn finish(mut self) -> Result<(Vec<super::Echo>, bool)> {
        // Let tcpdump deliver its final buffered packet batch and statistics.
        // Killing SSH as soon as ping reports completion can truncate seq 100.
        // Incomplete/failed captures remain failures after this bounded drain.
        let waited = self
            .child
            .wait_until(oer_host_os_process::deadline::Deadline::after(
                std::time::Instant::now(),
                Duration::from_secs(10),
            ));
        let status = self.child.try_wait().ok().flatten();
        let (complete, diagnostics) = self
            .diagnostics
            .take()
            .ok_or("missing capture status reader")?
            .join()
            .map_err(|_| "capture status reader panicked")?;
        let error = diagnostics
            .error
            .or_else(|| waited.as_ref().err().map(ToString::to_string));
        if let Some(command) = self.command.take() {
            command.finish(status, &diagnostics.text, error.as_deref());
        }
        let text = self
            .output
            .take()
            .ok_or("missing capture reader")?
            .join()
            .map_err(|_| "capture reader panicked")??;
        completed_observation(
            &text,
            waited.is_ok_and(|status| status.success()),
            complete,
            self.count,
        )
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.child.stop();
        if let Some(command) = self.command.take() {
            let diagnostics = self
                .diagnostics
                .take()
                .and_then(|reader| reader.join().ok());
            let (stderr, error) = diagnostics.map_or_else(
                || {
                    (
                        String::new(),
                        Some("capture stderr reader unavailable".to_owned()),
                    )
                },
                |(_, diagnostics)| (diagnostics.text, diagnostics.error),
            );
            command.finish(
                self.child.try_wait().ok().flatten(),
                &stderr,
                error
                    .as_deref()
                    .or(Some("capture stopped before completion")),
            );
        }
        if let Some(output) = self.output.take() {
            let _ = output.join();
        }
    }
}

fn completed_observation(
    text: &str,
    exited: bool,
    healthy: bool,
    count: EchoCount,
) -> Result<(Vec<super::Echo>, bool)> {
    let echoes = super::parse_echoes(text)?;
    let complete = exited && healthy && echoes.len() == frames(count);
    Ok((echoes, complete))
}

/// AP-STA-DISCONNECTED events after subscription only. Historical log records
/// are excluded, including a previous run of the same target MAC: the one
/// history line `logread -l 1` replays arrives once the follow subscription
/// exists, and the observer turns it into its readiness marker.
pub struct Departure {
    child: Child,
    output: Option<JoinHandle<Result<String>>>,
    diagnostics: Option<JoinHandle<Stderr>>,
    command: Option<CommandObservation>,
}

/// What a departure observer saw between its readiness and its finish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepartureOutcome {
    /// Exactly one departure of the target.
    Unique,
    /// No departure of the target.
    Absent,
    /// More than one departure of the target.
    Duplicate,
    /// The observer exited before it was finished; its count is not final.
    Ended,
}

impl std::fmt::Display for DepartureOutcome {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Unique => "one departure event",
            Self::Absent => "no departure event",
            Self::Duplicate => "more than one departure event",
            Self::Ended => "departure observer exited before it was finished",
        })
    }
}

const READY: &str = "ready";
const DEPARTED: &str = "departure";
/// The observer output kept in a failed observation's record.
const RECORDED_OUTPUT: usize = 512;

/// The outcome of an observer whose standard output is `text` and which had
/// (`ended`) or had not exited by itself when it was finished. The output is
/// the readiness marker, then one line per departure.
pub fn departure_outcome(text: &str, ended: bool) -> Result<DepartureOutcome> {
    let mut lines = text.lines();
    if lines.next() != Some(READY) {
        return Err("departure observer output has no readiness marker".to_owned());
    }
    let mut departures = 0_usize;
    for line in lines {
        if line != DEPARTED {
            return Err("invalid departure observation".to_owned());
        }
        departures += 1;
    }
    Ok(match (ended, departures) {
        (true, _) => DepartureOutcome::Ended,
        (false, 0) => DepartureOutcome::Absent,
        (false, 1) => DepartureOutcome::Unique,
        (false, _) => DepartureOutcome::Duplicate,
    })
}

/// Read the observer's output within the memory bound, signalling `ready`
/// when its first line is the readiness marker.
fn departure_output(reader: impl Read, ready: mpsc::SyncSender<()>) -> Result<String> {
    let mut reader = BufReader::new(reader.take(128 * 1024 + 1));
    let mut bytes = Vec::new();
    loop {
        let start = bytes.len();
        let read = reader
            .read_until(b'\n', &mut bytes)
            .map_err(|_| "cannot read router observation")?;
        if read == 0 {
            break;
        }
        if start == 0 && bytes.trim_ascii_end() == READY.as_bytes() {
            let _ = ready.try_send(());
        }
    }
    if bytes.len() > 128 * 1024 {
        return Err("router observation exceeded memory bound".to_owned());
    }
    String::from_utf8(bytes).map_err(|_| "router observation is not UTF-8".to_owned())
}

impl Departure {
    /// Subscribe to the router log and return once the subscription is
    /// ready (at most 10 s), so an event the caller causes next is seen.
    pub fn start(ssh: &Ssh, target: Mac) -> Result<Self> {
        let pipeline = format!(
            "logread -f -l 1 | awk -v target={} 'NR==1 {{print \"{READY}\"; fflush(); next}} /AP-STA-DISCONNECTED/ && index(tolower($0),target) {{print \"{DEPARTED}\"; fflush()}}'",
            quote(&super::mac_text(target))?
        );
        let script = format!("exec timeout 240 sh -c {}", quote(&pipeline)?);
        let mut child = ssh.start(&script)?;
        let stdout = child
            .take_stdout()
            .ok_or("departure observer has no stdout")?;
        let stderr = child
            .take_stderr()
            .ok_or("departure observer has no stderr")?;
        let (ready, readiness) = mpsc::sync_channel(1);
        let diagnostics = std::thread::spawn(move || read_stderr(stderr, |_| {}));
        let output = std::thread::spawn(move || departure_output(stdout, ready));
        let mut departure = Self {
            child,
            output: Some(output),
            diagnostics: Some(diagnostics),
            command: Some(ssh.observe(&script)),
        };
        if readiness.recv_timeout(Duration::from_secs(10)).is_err() {
            let reason = "departure observer did not become ready";
            return Err(match departure.close(Some(reason)) {
                Err(error) => error,
                Ok(_) => reason.to_owned(),
            });
        }
        Ok(departure)
    }

    /// Stop the observer and classify what it saw. Anything but
    /// [`DepartureOutcome::Unique`] is recorded with the observer output.
    pub fn finish(mut self) -> Result<DepartureOutcome> {
        self.close(None)
    }

    /// Stop the observer, record it with its output unless it saw one
    /// departure, and return its outcome. `stopped` names why the observer
    /// stops before its caller finished it.
    fn close(&mut self, stopped: Option<&str>) -> Result<DepartureOutcome> {
        let ended = self
            .child
            .try_wait()
            .map(|status| status.is_some())
            .map_err(|_| "cannot read departure observer status".to_owned());
        let _ = self.child.stop();
        let status = self.child.try_wait().ok().flatten();
        let diagnostics = self
            .diagnostics
            .take()
            .and_then(|reader| reader.join().ok())
            .unwrap_or_else(|| Stderr {
                text: String::new(),
                error: Some("departure stderr reader unavailable".to_owned()),
            });
        let text = self
            .output
            .take()
            .ok_or_else(|| "departure reader unavailable".to_owned())
            .and_then(|reader| {
                reader
                    .join()
                    .map_err(|_| "departure reader panicked".to_owned())
            })
            .and_then(|text| text);
        let outcome = match (stopped, &diagnostics.error, &text) {
            (Some(stopped), _, _) => Err(stopped.to_owned()),
            (None, Some(error), _) => Err(format!("departure observer stderr failed: {error}")),
            (None, None, Err(error)) => Err(error.clone()),
            (None, None, Ok(text)) => ended.and_then(|ended| departure_outcome(text, ended)),
        };
        if let Some(command) = self.command.take() {
            let error = match &outcome {
                Ok(DepartureOutcome::Unique) => None,
                Ok(outcome) => Some(outcome.to_string()),
                Err(error) => Some(error.clone()),
            }
            .map(|error| {
                let output = text.as_deref().unwrap_or_default();
                let kept = output
                    .char_indices()
                    .nth(RECORDED_OUTPUT)
                    .map_or(output, |(end, _)| &output[..end]);
                format!("{error}; observer output {kept:?}")
            });
            command.finish(status, &diagnostics.text, error.as_deref());
        }
        outcome
    }
}

impl Drop for Departure {
    fn drop(&mut self) {
        if self.command.is_some() {
            let _ = self.close(Some("departure observer stopped before completion"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn departure_outcome_counts_only_events_after_readiness() {
        assert_eq!(
            departure_outcome("ready\ndeparture\n", false),
            Ok(DepartureOutcome::Unique)
        );
        assert_eq!(
            departure_outcome("ready\n", false),
            Ok(DepartureOutcome::Absent)
        );
        assert_eq!(
            departure_outcome("ready\ndeparture\ndeparture\n", false),
            Ok(DepartureOutcome::Duplicate)
        );
        assert_eq!(
            departure_outcome("ready\ndeparture\n", true),
            Ok(DepartureOutcome::Ended)
        );
        assert_eq!(
            departure_outcome("ready\n", true),
            Ok(DepartureOutcome::Ended)
        );
    }

    #[test]
    fn departure_without_readiness_or_with_foreign_lines_is_an_error() {
        assert!(departure_outcome("", false).is_err());
        assert!(departure_outcome("departure\n", false).is_err());
        assert!(departure_outcome("ready\ndeparture\nother\n", false).is_err());
        assert!(departure_outcome("ready\ndeparture\nother\n", true).is_err());
    }

    #[test]
    fn departure_readiness_is_signalled_by_the_first_line_only() {
        let (ready, readiness) = mpsc::sync_channel(1);
        let text = departure_output(&b"ready\ndeparture\n"[..], ready).unwrap();
        assert_eq!(text, "ready\ndeparture\n");
        assert!(readiness.try_recv().is_ok());
        let (ready, readiness) = mpsc::sync_channel(1);
        departure_output(&b"departure\nready\n"[..], ready).unwrap();
        assert!(readiness.try_recv().is_err());
        let (ready, _) = mpsc::sync_channel(1);
        let oversized = vec![b'x'; 128 * 1024 + 1];
        assert!(departure_output(&oversized[..], ready).is_err());
    }
    #[test]
    fn peer_window_requires_every_reply_and_a_healthy_complete_capture() {
        let text = (1..=10)
            .flat_map(|sequence| {
                [false, true].map(move |reply| {
                    format!(
                        "{}.{:06} IP {} > {}: ICMP echo {}, id 8, seq {sequence}, length 64\n",
                        1792590000_u64 + sequence,
                        u32::from(reply) * 1000,
                        if reply { "192.0.2.8" } else { "192.0.2.1" },
                        if reply { "192.0.2.1" } else { "192.0.2.8" },
                        if reply { "reply" } else { "request" }
                    )
                })
            })
            .collect::<String>();
        let result = |text: &str, exited, healthy| {
            completed_observation(text, exited, healthy, EchoCount::Ten)
        };
        assert!(result(&text, true, true).unwrap().1);
        assert!(!result(&text, false, true).unwrap().1);
        assert!(!result(&text, true, false).unwrap().1);
        assert!(
            !result(
                &text.lines().take(19).collect::<Vec<_>>().join("\n"),
                true,
                true
            )
            .unwrap()
            .1
        );
        assert!(
            !completed_observation(&text, true, true, EchoCount::Hundred)
                .unwrap()
                .1
        );
    }
}
