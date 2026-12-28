//! What a case runs on the stand's equipment beside its devices: an operation of the LAB
//! service under the run's lease, whose octets go to a file while the case goes on.
//!
//! The harness knows no equipment. A group's cases name the resources they need
//! ([`Need`](crate::Need)), the case says the operation, and what its octets and its result mean
//! is the scenario's.
//!
//! An operation's thread takes its octets as they come, since the client keeps few and drops
//! the rest. [`Operating`] is the case's side of it: its drop asks the operation to stop and
//! waits for nothing, so every way out of a case stops it. The runner awaits the end of each
//! before the next case begins ([`Left::settle`]).

use std::{io::Write, path::PathBuf, sync::Arc, time::Duration};

use oer_lab_client::{client::Event, protocol::Operation};
use oer_os_clock::{Mailbox, Received, Sender, Unread, WaitClock, mailbox, span};
use oer_portable_time_values::Instant;

use crate::Failure;

/// How long the runner waits for the end of what a case left running: a service that ends an
/// operation answers with its result, and the longest of them, a capture's, is bounded by a
/// second and a half and two waits of ten seconds (`oer-lab-capture`, `monitor`).
const SETTLE: Duration = Duration::from_secs(60);

/// How often a wait looks at the run's cancellation.
const LOOK: Duration = Duration::from_millis(100);

/// Ask an operation to stop. A service that cannot be asked is gone, and the operation's next
/// event is its end, which says so.
type Stop = Arc<dyn Fn() + Send + Sync>;

/// An operation that the service runs.
pub(crate) struct Started {
    /// Its next event, waited for.
    pub(crate) events: Box<dyn FnMut() -> Event + Send>,
    pub(crate) stop: Stop,
}

/// The stand's equipment under the run's lease, and the run's files.
pub(crate) trait Equipment {
    fn start(&self, operation: Operation) -> Result<Started, String>;
    /// A new file of the run for what `name` gives in `case`.
    fn file(&self, case: &str, name: &str) -> Result<(PathBuf, Box<dyn Write + Send>), String>;
    /// The time that the waits for an operation go by.
    fn clock(&self) -> Arc<dyn WaitClock>;
}

/// What an operation gave.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Operated {
    /// Its octets.
    pub file: PathBuf,
    /// How many they are.
    pub octets: u64,
    /// The service's result.
    pub result: serde_json::Value,
}

/// What an operation's thread tells the case.
enum Word {
    Ready,
    Ended(Result<Operated, String>),
}

/// An operation that runs beside the case. Its drop asks for its stop.
#[must_use = "an operation runs as long as its guard lives"]
pub struct Operating {
    name: String,
    stop: Stop,
    words: Mailbox<Word>,
    clock: Arc<dyn WaitClock>,
}

/// The runner's side of an operation that a case began.
pub(crate) struct Left {
    pub(crate) name: String,
    pub(crate) file: PathBuf,
    ended: Mailbox<Result<Operated, String>>,
    clock: Arc<dyn WaitClock>,
}

/// Start `operation`, which the case `case` calls `name`.
pub(crate) fn start(
    equipment: &dyn Equipment,
    case: &str,
    name: &str,
    operation: Operation,
) -> Result<(Operating, Left), String> {
    let (path, file) = equipment.file(case, name)?;
    let Started { events, stop } = equipment.start(operation)?;
    let (word, words) = mailbox();
    let (end, ended) = mailbox();
    let clock = equipment.clock();
    let follower = Follower {
        file,
        path: path.clone(),
        stop: Arc::clone(&stop),
        word,
        end,
    };
    std::thread::spawn(move || follower.follow(events));
    let name = name.to_owned();
    Ok((
        Operating {
            name: name.clone(),
            stop,
            words,
            clock: Arc::clone(&clock),
        },
        Left {
            name,
            file: path,
            ended,
            clock,
        },
    ))
}

struct Follower {
    file: Box<dyn Write + Send>,
    path: PathBuf,
    stop: Stop,
    word: Sender<Word>,
    end: Sender<Result<Operated, String>>,
}

impl Follower {
    /// Take the operation's events to its end. Once octets are missing it is stopped, and its
    /// end is the reason.
    fn follow(mut self, mut events: Box<dyn FnMut() -> Event + Send>) {
        let mut octets = 0_u64;
        let mut gap = None;
        let ended = loop {
            let missing = match events() {
                Event::Output(bytes) if gap.is_none() => match self.file.write_all(&bytes) {
                    Ok(()) => {
                        octets = octets.saturating_add(bytes.len() as u64);
                        continue;
                    }
                    Err(error) => format!("{} was not written: {error}", self.path.display()),
                },
                Event::Output(_) => continue,
                Event::Ready => {
                    tell(&self.word, Word::Ready);
                    continue;
                }
                Event::Lost(bytes) => format!("{bytes} octets were lost to a slow reader"),
                Event::Finished(result) => break result,
            };
            if gap.is_none() {
                gap = Some(missing);
                (self.stop)();
            }
        };
        let ended = match (gap, self.file.flush()) {
            (Some(gap), _) => Err(gap),
            (None, Err(error)) => Err(format!("{} was not written: {error}", self.path.display())),
            (None, Ok(())) => ended.map(|result| Operated {
                file: self.path,
                octets,
                result,
            }),
        };
        tell(&self.end, ended.clone());
        tell(&self.word, Word::Ended(ended));
    }
}

/// Put `message` in the mailbox of the case, which may have let its guard go, or of the runner,
/// which may have stopped to wait.
fn tell<T>(to: &Sender<T>, message: T) {
    if let Err(Unread(message)) = to.send(message) {
        drop(message);
    }
}

/// The next message of `mailbox` before `deadline`, unless the run is cancelled first.
fn next<T>(mailbox: &Mailbox<T>, clock: &dyn WaitClock, deadline: Instant) -> Received<T> {
    loop {
        let look = clock.now().saturating_add(span(LOOK)).min(deadline);
        match mailbox.receive(clock, look) {
            Received::Deadline if look < deadline && !oer_os_process::cancellation_requested() => {}
            received => return received,
        }
    }
}

impl Operating {
    fn incomplete(&self, why: &str) -> Failure {
        Failure::Incomplete(format!("the operation `{}` {why}", self.name))
    }

    fn word(&self, limit: Duration, what: &str) -> Result<Word, Failure> {
        let deadline = self.clock.now().saturating_add(span(limit));
        match next(&self.words, &*self.clock, deadline) {
            Received::Message(word) => Ok(word),
            Received::Deadline if oer_os_process::cancellation_requested() => {
                Err(self.incomplete("was left: the run is cancelled"))
            }
            Received::Deadline => Err(self.incomplete(&format!("{what} within {limit:?}"))),
            Received::Closed => Err(self.incomplete("ended without a word")),
        }
    }

    /// Wait up to `limit` until the operation says that it is ready. What came before does not
    /// count.
    ///
    /// # Errors
    /// It ended instead, or said nothing: the case is incomplete.
    pub fn ready(&self, limit: Duration) -> Result<(), Failure> {
        match self.word(limit, "was not ready")? {
            Word::Ready => Ok(()),
            Word::Ended(Ok(_)) => Err(self.incomplete("ended before it was ready")),
            Word::Ended(Err(error)) => Err(self.incomplete(&format!("failed: {error}"))),
        }
    }

    /// Wait up to `limit` for what an operation gave that ends by itself.
    ///
    /// # Errors
    /// It failed, or did not end: the case is incomplete.
    pub fn finished(self, limit: Duration) -> Result<Operated, Failure> {
        let deadline = self.clock.now().saturating_add(span(limit));
        loop {
            let left = deadline.saturating_duration_since(self.clock.now());
            match self.word(Duration::from_micros(left.as_micros()), "did not end")? {
                Word::Ready => {}
                Word::Ended(ended) => {
                    return ended.map_err(|error| self.incomplete(&format!("failed: {error}")));
                }
            }
        }
    }

    /// Stop the operation and wait up to `limit` for what it gave.
    ///
    /// # Errors
    /// It failed, lost octets, or did not end: the case is incomplete.
    pub fn end(self, limit: Duration) -> Result<Operated, Failure> {
        (self.stop)();
        loop {
            match self.word(limit, "did not end")? {
                // The case never asked whether it was.
                Word::Ready => {}
                Word::Ended(ended) => {
                    return ended.map_err(|error| self.incomplete(&format!("failed: {error}")));
                }
            }
        }
    }
}

impl Drop for Operating {
    /// Ask for the stop and wait for nothing: the runner awaits the end. A second ask of one
    /// that ended changes nothing.
    fn drop(&mut self) {
        (self.stop)();
    }
}

impl Left {
    /// Wait for the operation's end, and give it for the run's results: its file, and its
    /// result or why it has none.
    ///
    /// # Errors
    /// It did not end: no other case may begin beside it.
    pub(crate) fn settle(self) -> Result<serde_json::Value, String> {
        let deadline = self.clock.now().saturating_add(span(SETTLE));
        let ended = match self.ended.receive(&*self.clock, deadline) {
            Received::Message(ended) => ended,
            Received::Closed => Err("it ended without a word".to_owned()),
            Received::Deadline => {
                return Err(format!(
                    "the operation `{}` runs still, {SETTLE:?} after its case",
                    self.name
                ));
            }
        };
        let file = self
            .file
            .file_name()
            .map(|file| file.to_string_lossy().into_owned());
        Ok(match ended {
            Ok(Operated { octets, result, .. }) => {
                serde_json::json!({ "file": file, "octets": octets, "result": result })
            }
            Err(error) => serde_json::json!({ "file": file, "error": error }),
        })
    }
}

#[cfg(test)]
mod tests;
