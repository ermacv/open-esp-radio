//! A board's console, followed over the resets that take its USB off the bus.
//!
//! The reset of the whole chip ends the console: the watchdog's wide one, which a program asks
//! for in a row of failures too, or the supply. The board is back on USB a second or two later.
//! So a console that closes is opened again, without a reset, up to a bound of openings that
//! gave nothing; whatever is heard makes the bound whole again.

use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use oer_board_host_link::REOPENED;
use oer_lab_client::client::{Input, Running};
use oer_os_process::deadline::{Deadline, Remaining};

/// How long is left until `deadline`; the longest there is for one that never
/// passes.
pub(crate) fn left(deadline: &Deadline) -> Duration {
    match deadline.remaining(Instant::now()) {
        Remaining::For(left) => left,
        Remaining::Spent => Duration::ZERO,
        Remaining::NoLimit => Duration::MAX,
    }
}

/// How a console that closed is opened again.
#[derive(Clone, Copy, Debug)]
pub struct Reopens {
    /// The openings in a row that may give nothing.
    pub openings: usize,
    /// The pause before each: a port that a reset takes away is there a moment longer.
    pub pause: Duration,
}

/// A stand's board is back on USB 1.6 s after its power, and each opening waits up to 10 s for
/// its port by itself.
pub const REOPENS: Reopens = Reopens {
    openings: 10,
    pause: Duration::from_millis(500),
};

/// The octets of a console as they came, and at last why it ended.
pub type Chunks = Receiver<Result<Vec<u8>, String>>;

/// An opening of a console: its octets, and what stops it; or why it was not opened.
pub type Opened<S> = Result<(Chunks, S), String>;

/// Stops the console's operation as it goes.
pub struct Stops(Input);

impl Stops {
    /// Send `bytes` to the board.
    pub fn send(&self, bytes: &[u8]) -> Result<(), String> {
        self.0.send(bytes)
    }
}

impl Drop for Stops {
    fn drop(&mut self) {
        // An operation that has ended needs no stop, and the lease's end stops any.
        let _ = self.0.cancel();
    }
}

/// What the operation `console` gives, as it comes.
pub fn chunks(console: Running) -> (Chunks, Stops) {
    let stop = Stops(console.input());
    let (send, chunks) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut console = console;
        let mut place = [0; 4096];
        loop {
            let why = match std::io::Read::read(&mut console, &mut place) {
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
            let _ = send.send(Err(why));
            return;
        }
    });
    (chunks, stop)
}

/// A console and how it is opened again: `open` opens it without a reset, and gives with its
/// octets what stops it.
pub struct Followed<S, O> {
    open: O,
    chunks: Chunks,
    /// Held for its end alone.
    stop: Option<S>,
    bound: Reopens,
    /// The openings that may still give nothing.
    left: usize,
}

impl<S, O: FnMut() -> Opened<S>> Followed<S, O> {
    /// Follow the console opened as `first`.
    pub fn new((chunks, stop): (Chunks, S), bound: Reopens, open: O) -> Self {
        Self {
            open,
            chunks,
            stop: Some(stop),
            bound,
            left: bound.openings,
        }
    }

    /// The next octets within `within`; none when none came. A console that was opened again
    /// begins with [`REOPENED`], which its reader takes as any other.
    ///
    /// # Errors
    /// The console closed, and as many openings as the bound has gave nothing: why the last
    /// one ended.
    pub fn next(&mut self, within: Duration) -> Result<Option<Vec<u8>>, String> {
        let deadline = Deadline::after(Instant::now(), within);
        loop {
            let left = self::left(&deadline);
            let ended = match self.chunks.recv_timeout(left) {
                Ok(Ok(octets)) => {
                    self.left = self.bound.openings;
                    return Ok(Some(octets));
                }
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Ok(Err(why)) => why,
                Err(RecvTimeoutError::Disconnected) => "its reader ended".to_owned(),
            };
            let heard = self.left == self.bound.openings;
            self.reopen(ended)?;
            if heard {
                return Ok(Some(REOPENED.to_vec()));
            }
        }
    }

    /// What the console that is open now is held by; none after it was given up.
    pub fn held(&self) -> Option<&S> {
        self.stop.as_ref()
    }

    fn reopen(&mut self, mut ended: String) -> Result<(), String> {
        // The operation that ended goes before the next one asks for the board.
        self.stop = None;
        while let Some(left) = self.left.checked_sub(1) {
            self.left = left;
            std::thread::sleep(self.bound.pause);
            match (self.open)() {
                Ok((chunks, stop)) => {
                    self.chunks = chunks;
                    self.stop = Some(stop);
                    return Ok(());
                }
                Err(why) => ended = why,
            }
        }
        Err(format!(
            "the board's console closed and gave nothing in {} openings: {ended}",
            self.bound.openings
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUND: Reopens = Reopens {
        openings: 3,
        pause: Duration::ZERO,
    };
    /// Longer than any test takes: what is waited for is there already.
    const LONG: Duration = Duration::from_secs(3_600);

    /// A console that gives `lines` and closes.
    fn closes(lines: &[&str]) -> (Chunks, ()) {
        let (send, receive) = std::sync::mpsc::channel();
        for line in lines {
            send.send(Ok(line.as_bytes().to_vec())).unwrap();
        }
        send.send(Err("it closed".to_owned())).unwrap();
        (receive, ())
    }

    /// Every line of the consoles that open one after the other, and the openings made.
    fn heard(first: &[&str], next: &[Result<&[&str], &str>]) -> (Vec<String>, usize, String) {
        let mut openings = 0;
        let mut rest = next.iter();
        let mut heard = Vec::new();
        let mut followed = Followed::new(closes(first), BOUND, || {
            openings += 1;
            match rest.next() {
                Some(Ok(lines)) => Ok(closes(lines)),
                Some(Err(why)) => Err((*why).to_owned()),
                None => Err("the board's port is gone".to_owned()),
            }
        });
        let why = loop {
            match followed.next(LONG) {
                Ok(Some(octets)) => heard.push(String::from_utf8(octets).unwrap()),
                Ok(None) => panic!("nothing is waited for"),
                Err(why) => break why,
            }
        };
        (heard, openings, why)
    }

    /// The old port may be opened once more and close at once, and the new one is not there yet.
    #[test]
    fn a_board_is_followed_over_each_reset_that_takes_its_console_away() {
        let away = [Ok(&[][..]), Err("no such device")];
        let again = str::from_utf8(REOPENED).unwrap();
        let (heard, openings, why) = heard(
            &["one"],
            &[
                away[0],
                away[1],
                Ok(&["two"]),
                away[1],
                away[0],
                Ok(&["three"]),
            ],
        );
        assert_eq!(heard, ["one", again, "two", again, "three"]);
        // Two losses of three openings, then a third of as many that gave nothing.
        assert_eq!(openings, 9);
        assert!(
            why.ends_with("in 3 openings: the board's port is gone"),
            "{why}"
        );
    }

    #[test]
    fn a_console_that_opens_and_says_nothing_is_given_up_at_the_bound() {
        let silent: [Result<&[&str], &str>; 5] = [Ok(&[]); 5];
        let (heard, openings, why) = heard(&["one"], &silent);
        assert_eq!(heard, ["one", str::from_utf8(REOPENED).unwrap()]);
        assert_eq!(openings, 3);
        assert!(why.ends_with("it closed"), "{why}");
    }

    #[test]
    fn a_console_that_stays_silent_is_not_closed() {
        let (_send, lines) = std::sync::mpsc::channel();
        let mut followed = Followed::new((lines, ()), BOUND, || {
            panic!("nothing closed");
            #[expect(unreachable_code, reason = "the type of an opening")]
            Err(String::new())
        });
        assert_eq!(followed.next(Duration::ZERO), Ok(None));
    }
}
