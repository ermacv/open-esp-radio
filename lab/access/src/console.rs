//! A board's console, the same whichever way it came: its octets as they come, what stops it, and the socket
//! that a host link reads and writes.

use std::{
    io::{Read as _, Write as _},
    os::unix::net::UnixStream,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
};

use oer_board_device::port::Port;
use oer_lab_client::client::{Input, Running};

/// The octets of a console as they came, and at last why it ended.
pub type Chunks = Receiver<Result<Vec<u8>, String>>;

/// An open console: its octets, and what stops it.
pub type Console = (Chunks, Stops);

/// Stops its console as it goes: the port is free behind it.
pub struct Stops(By);

enum By {
    Service(Input),
    Port {
        input: Sender<Vec<u8>>,
        stop: Arc<AtomicBool>,
        reader: Option<JoinHandle<()>>,
    },
}

impl Stops {
    /// Send `bytes` to the board.
    ///
    /// # Errors
    /// The console is over.
    pub fn send(&self, bytes: &[u8]) -> Result<(), String> {
        match &self.0 {
            By::Service(input) => input.send(bytes),
            By::Port { input, .. } => input
                .send(bytes.to_vec())
                .map_err(|_| "the console is over".to_owned()),
        }
    }
}

impl Drop for Stops {
    fn drop(&mut self) {
        match &mut self.0 {
            By::Service(input) => {
                // An operation that has ended needs no stop, and the lease's end stops any.
                let _ended: Result<(), String> = input.cancel();
            }
            By::Port { stop, reader, .. } => {
                stop.store(true, Ordering::SeqCst);
                // The port closes with its reader. One that panicked said so itself.
                let _closed: Option<std::thread::Result<()>> = reader.take().map(JoinHandle::join);
            }
        }
    }
}

/// What the service's operation `console` gives, as it comes.
pub(crate) fn of_service(mut console: Running) -> Console {
    let stop = Stops(By::Service(console.input()));
    let (send, chunks) = channel();
    std::thread::spawn(move || {
        let mut place = [0; 4096];
        loop {
            let why = match console.read(&mut place) {
                Ok(0) => {
                    let ended = console.finish(&mut std::io::sink());
                    ended.map_or_else(|why| why, |_| "it closed".to_owned())
                }
                Ok(length) => {
                    let octets = place.get(..length).unwrap_or_default().to_vec();
                    if send.send(Ok(octets)).is_err() {
                        return;
                    }
                    continue;
                }
                Err(error) => error.to_string(),
            };
            let _nobody_listens = send.send(Err(why));
            return;
        }
    });
    (chunks, stop)
}

/// What the open `port` gives, as it comes.
pub(crate) fn of_port(port: Port) -> Console {
    let (input, from_us) = channel();
    let (send, chunks) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    let reader = std::thread::spawn(move || {
        let ended = oer_board_device::console::duplex(
            port,
            |wait| from_us.recv_timeout(wait),
            |octets| {
                if !octets.is_empty() {
                    let _nobody_listens = send.send(Ok(octets.to_vec()));
                }
            },
            &stopped,
        );
        let why = ended.map_or_else(|error| error.to_string(), |()| "it closed".to_owned());
        let _nobody_listens = send.send(Err(why));
    });
    let stop = Stops(By::Port {
        input,
        stop,
        reader: Some(reader),
    });
    (chunks, stop)
}

/// `console` as a local socket, the serial line of a host link: closing the link's end stops the console, and
/// the console's end closes the line.
///
/// # Errors
/// The socket pair could not be made.
pub fn line((chunks, stop): Console) -> std::io::Result<UnixStream> {
    let (line, served) = UnixStream::pair()?;
    let mut to_link = served.try_clone()?;
    let mut from_link = served;
    std::thread::spawn(move || {
        while let Ok(Ok(octets)) = chunks.recv() {
            if to_link.write_all(&octets).is_err() {
                break;
            }
        }
        let _gone = to_link.shutdown(std::net::Shutdown::Both);
    });
    std::thread::spawn(move || {
        let mut place = [0; 4096];
        while let Ok(length @ 1..) = from_link.read(&mut place) {
            if stop.send(place.get(..length).unwrap_or_default()).is_err() {
                break;
            }
        }
        // The link is gone, or the console: it stops with `stop`.
    });
    Ok(line)
}
