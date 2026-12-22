//! A board's console: the one reader of its serial lines,
//! bounded reads, and the ROM's reset line.
//!
//! A console is a [`Port`] opened through `crate::reset`'s openers only,
//! which never reset the chip on their own.

use crate::port::Port;
use std::{
    io::{self, Read as _},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// How long one wait of a direction of [`duplex`] lasts before it looks
/// whether the console is over.
const LOOK: Duration = Duration::from_millis(50);

/// Carry a console both ways until `stop`: what `port` gives goes to
/// `output`, what `input` gives to `port`. Each direction has a thread, so
/// neither waits for the other: a board that says nothing gets its input as it
/// comes. `input` waits for the next chunk at most the time it is given; once
/// it is disconnected nothing more is written, and the board is still read.
///
/// # Errors
///
/// The port's failure in either direction, which ends both.
pub fn duplex(
    mut port: Port,
    input: impl FnMut(Duration) -> Result<Vec<u8>, mpsc::RecvTimeoutError>,
    output: impl Fn(&[u8]) + Sync,
    stop: &AtomicBool,
) -> io::Result<()> {
    port.set_timeout(LOOK)?;
    let writer = port.try_clone()?;
    carry(port, writer, input, output, stop)
}

/// [`duplex`] over the port's two ends; a read that `reader` bounds ends with
/// `TimedOut`.
fn carry(
    mut reader: impl io::Read + Send,
    mut writer: impl io::Write,
    mut input: impl FnMut(Duration) -> Result<Vec<u8>, mpsc::RecvTimeoutError>,
    output: impl Fn(&[u8]) + Sync,
    stop: &AtomicBool,
) -> io::Result<()> {
    // One direction's failure is the other's end.
    let failed = AtomicBool::new(false);
    let over = || stop.load(Ordering::SeqCst) || failed.load(Ordering::SeqCst);
    let mut read = || {
        let mut buffer = vec![0; 4096];
        while !over() {
            match reader.read(&mut buffer) {
                Ok(read) => output(buffer.get(..read).unwrap_or_default()),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    };
    let mut write = || {
        while !over() {
            match input(LOOK) {
                Ok(bytes) => writer.write_all(&bytes)?,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(())
    };
    let ended = |result: io::Result<()>| {
        if result.is_err() {
            failed.store(true, Ordering::SeqCst);
        }
        result
    };
    std::thread::scope(|scope| {
        let reading = scope.spawn(|| ended(read()));
        let written = ended(write());
        let read = reading
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        written.and(read)
    })
}

/// The lines a console receives. Dropping it stops its reader and waits
/// until the reader has closed the port, so the port never outlives it (nor
/// the device lock its owner holds beside it).
pub struct Lines {
    receiver: Option<mpsc::Receiver<Vec<u8>>>,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl std::ops::Deref for Lines {
    type Target = mpsc::Receiver<Vec<u8>>;

    fn deref(&self) -> &Self::Target {
        self.receiver.as_ref().expect("present until dropped")
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        drop(self.receiver.take());
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

/// The lines `serial` receives, until the [`Lines`] are dropped. An empty
/// message only keeps the reader alive and is no line.
pub fn lines(mut serial: Port) -> Lines {
    let (lines, received) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut pending = Vec::new();
        let mut buffer = [0; 4096];
        loop {
            match serial.read(&mut buffer) {
                Ok(0) => {}
                Ok(read) => pending.extend_from_slice(&buffer[..read]),
                Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {}
                Err(_) => return,
            }
            while let Some(end) = pending.iter().position(|&byte| byte == b'\n') {
                let mut line = pending.drain(..=end).collect::<Vec<_>>();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if lines.send(line).is_err() {
                    return;
                }
            }
            // A dropped receiver is noticed at the next line; stop polling an
            // idle console once nobody listens.
            if lines.send(Vec::new()).is_err() {
                return;
            }
        }
    });
    Lines {
        receiver: Some(received),
        reader: Some(reader),
    }
}

/// Everything `serial` receives within `watch`, as text.
pub fn read_for(mut serial: Port, watch: Duration) -> String {
    let started = Instant::now();
    let mut console = Vec::new();
    let mut buffer = [0_u8; 1024];
    while started.elapsed() < watch {
        match serial.read(&mut buffer) {
            Ok(read) => console.extend_from_slice(&buffer[..read]),
            Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {}
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&console).into_owned()
}

/// The ROM's `rst:… boot:…` line among `lines` within `within`.
pub fn rom_line(lines: &mpsc::Receiver<Vec<u8>>, within: Duration) -> Option<String> {
    let deadline = Instant::now() + within;
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        match lines.recv_timeout(remaining) {
            Ok(line) => {
                let text = String::from_utf8_lossy(&line).trim().to_owned();
                if oer_board_identity::rom::is_reset_line(&text) {
                    return Some(text);
                }
            }
            Err(_) => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests;
