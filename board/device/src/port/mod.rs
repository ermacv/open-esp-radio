//! A board's serial port: the one opener of every serial line the host
//! uses, for consoles, resets, flash writes, the DUT session and peer
//! consoles.
//!
//! A [`Port`] is opened by path with its [`Settings`]: line rate, read
//! timeout, how the modem lines are left at open, and how long an open is
//! retried while the device is still busy or returning. It speaks no
//! protocol: what is written and read, and which reset sequence the lines
//! perform, belongs to its caller (the reset, console and
//! flash modules, the DUT link and the peer console).
//! Open errors retain the typed [`serialport::Error`] beneath their path
//! context, including errors before a protocol connection is established.

use std::{
    io,
    os::fd::{AsRawFd, OwnedFd, RawFd},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serialport::SerialPort as _;

/// How the modem lines are left when a port opens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lines {
    /// As the open leaves them: a caller that drives a reset sequence or
    /// attaches to a running target sets them itself.
    Kept,
    /// RTS released before DTR, so the lines never pass through the
    /// reset-with-boot-strap state: opening a USB serial port with the
    /// default lines resets an Espressif chip, and a UART bridge's lines
    /// drive EN and BOOT.
    Released,
}

/// How a port is opened.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Settings {
    /// Line rate in baud.
    pub baud: u32,
    /// How long a blocking read waits for a byte.
    pub timeout: Duration,
    /// The modem lines after the open.
    pub lines: Lines,
    /// How long a failed open is tried again: a port the reader of a
    /// previous session still holds, or one that is returning after a
    /// reset, opens a moment later.
    pub busy: Duration,
}

impl Settings {
    /// A board console: 115200 baud, 200 ms reads, lines released, one
    /// attempt.
    pub const CONSOLE: Self = Self {
        baud: 115_200,
        timeout: Duration::from_millis(200),
        lines: Lines::Released,
        busy: Duration::ZERO,
    };

    /// These settings with `timeout` for reads.
    #[must_use]
    pub const fn timeout(self, timeout: Duration) -> Self {
        Self { timeout, ..self }
    }

    /// These settings with the lines left as `lines`.
    #[must_use]
    pub const fn lines(self, lines: Lines) -> Self {
        Self { lines, ..self }
    }

    /// These settings, retrying a failed open for `busy`.
    #[must_use]
    pub const fn busy(self, busy: Duration) -> Self {
        Self { busy, ..self }
    }
}

/// Pause between attempts to open a busy port.
const BUSY_RETRY: Duration = Duration::from_millis(20);

#[derive(Debug)]
struct OpenFailure {
    path: PathBuf,
    source: serialport::Error,
}

impl std::fmt::Display for OpenFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "open {}: {}", self.path.display(), self.source)
    }
}

impl std::error::Error for OpenFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// An open serial port.
pub struct Port {
    path: PathBuf,
    serial: serialport::TTYPort,
}

impl std::fmt::Debug for Port {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Port")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Port {
    /// Open the port at `path` with `settings`.
    pub fn open(path: &Path, settings: Settings) -> io::Result<Self> {
        let serial = retrying(settings.busy, || {
            serialport::new(path.to_string_lossy(), settings.baud)
                .timeout(settings.timeout)
                .open_native()
        })
        .map_err(|error| {
            io::Error::new(
                io::Error::from(error.clone()).kind(),
                OpenFailure {
                    path: path.to_owned(),
                    source: error,
                },
            )
        })?;
        let mut port = Self {
            path: path.to_owned(),
            serial,
        };
        if settings.lines == Lines::Released {
            port.set_rts(false)?;
            port.set_dtr(false)?;
        }
        Ok(port)
    }

    /// The path the port was opened at.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Drive RTS (`true` asserts it).
    pub fn set_rts(&mut self, level: bool) -> io::Result<()> {
        Ok(self.serial.write_request_to_send(level)?)
    }

    /// Drive DTR (`true` asserts it).
    pub fn set_dtr(&mut self, level: bool) -> io::Result<()> {
        Ok(self.serial.write_data_terminal_ready(level)?)
    }

    /// Discard what was received and not read yet.
    pub fn clear_input(&mut self) -> io::Result<()> {
        Ok(self.serial.clear(serialport::ClearBuffer::Input)?)
    }

    /// Wait at most `timeout` for a blocking read.
    pub fn set_timeout(&mut self, timeout: Duration) -> io::Result<()> {
        Ok(self.serial.set_timeout(timeout)?)
    }

    /// The open port once more: what one of the two reads the other writes
    /// meanwhile. It reads with this one's timeout.
    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            path: self.path.clone(),
            serial: self.serial.try_clone_native()?,
        })
    }

    /// The serial port itself, for espflash's connection.
    pub fn into_native(self) -> serialport::TTYPort {
        self.serial
    }
}

impl io::Read for Port {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.serial.read(buffer)
    }
}

impl io::Write for Port {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.serial.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.serial.flush()
    }
}

impl AsRawFd for Port {
    fn as_raw_fd(&self) -> RawFd {
        self.serial.as_raw_fd()
    }
}

impl From<Port> for OwnedFd {
    fn from(port: Port) -> Self {
        oer_host_os_serial::owned_descriptor(port.serial)
    }
}

/// Retry `open` for `within`: a port that just returned, or that the reader
/// of a previous reset still holds, opens a moment later.
pub fn retrying<T, E>(
    within: Duration,
    open: impl FnMut() -> std::result::Result<T, E>,
) -> std::result::Result<T, E> {
    let started = Instant::now();
    retried(within, || started.elapsed(), std::thread::sleep, open)
}

/// [`retrying`] by the time `elapsed` tells and the pause `pause` makes. The first
/// attempt is made whatever `within` is.
fn retried<T, E>(
    within: Duration,
    elapsed: impl Fn() -> Duration,
    pause: impl Fn(Duration),
    mut open: impl FnMut() -> std::result::Result<T, E>,
) -> std::result::Result<T, E> {
    loop {
        match open() {
            Err(_) if elapsed() < within => pause(BUSY_RETRY),
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_compose_from_the_console_defaults() {
        let settings = Settings::CONSOLE
            .timeout(Duration::from_millis(50))
            .lines(Lines::Kept)
            .busy(Duration::from_secs(2));
        assert_eq!(settings.baud, 115_200);
        assert_eq!(settings.timeout, Duration::from_millis(50));
        assert_eq!(settings.lines, Lines::Kept);
        assert_eq!(settings.busy, Duration::from_secs(2));
        assert_eq!(Settings::CONSOLE.lines, Lines::Released);
    }

    /// Open a port that is refused `refusals` times, within 100 ms of a time that only
    /// the pauses pass; with it, how often it was tried.
    fn opened_after(refusals: u32) -> (std::result::Result<(), u32>, u32) {
        let time = std::cell::Cell::new(Duration::ZERO);
        let mut tried = 0;
        let opened = retried(
            Duration::from_millis(100),
            || time.get(),
            |pause| time.set(time.get() + pause),
            || {
                tried += 1;
                if tried <= refusals {
                    Err(tried)
                } else {
                    Ok(())
                }
            },
        );
        (opened, tried)
    }

    #[test]
    fn a_port_refused_at_first_is_opened_and_one_refused_for_good_is_the_last_refusal() {
        assert_eq!(opened_after(0), (Ok(()), 1));
        // udev has not given it to the stand's group yet.
        assert_eq!(opened_after(3), (Ok(()), 4));
        // A pause of 20 ms: the sixth attempt is the first at the end of the time.
        assert_eq!(opened_after(u32::MAX), (Err(6), 6));
    }
}
