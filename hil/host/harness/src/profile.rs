//! The profile of each case: which functions the device's hart was in while
//! the case ran, for an image that serves `profile/sampler`.
//!
//! The image keeps the ticks of some tens of milliseconds, so they are taken
//! while the case waits for its responses ([`Profile::collect`], between two
//! waits of [`SLICE`]) and once more at its end. What the case computes on the
//! host between two requests is no time of the device's work: ticks that find
//! no room then are counted by the image, and the table says them.

use std::time::Duration;

use oer_analysis_profile::{Account, Code, Images, NamedImage, Sample, Table};
use oer_board_host_link::{Boot, Link};
use oer_hil_services_profile::sampler::{
    Session, Start, Started, Stop, Stopping, Take, Taken, Tick,
};
use oer_portable_values_address_space::Address;

/// How long a case waits for its response between two collections.
pub(crate) const SLICE: Duration = Duration::from_millis(10);
/// A request of the profile: answered in the step that reads it.
const ANSWER: Duration = Duration::from_secs(2);
/// The answers asked for the last ticks and the account, a [`PAUSE`] apart: a
/// session ends at its next tick.
const LAST_ANSWERS: u32 = 100;
const PAUSE: Duration = Duration::from_millis(5);

/// The profile of one device's cases.
pub(crate) struct Profile<'a> {
    period: Duration,
    code: &'a dyn Code,
    session: Taking,
    /// Waits between two of the last answers.
    pause: fn(Duration),
}

/// The session of the case that runs.
enum Taking {
    None,
    Runs(Vec<Sample>),
    /// It was lost, and why.
    Lost(String),
}

/// What a case's profile came to: the table, or why there is none.
pub(crate) type Report = Result<Table, String>;

impl<'a> Profile<'a> {
    /// A session of one tick every `period` a case, its addresses named
    /// by `code`.
    pub(crate) fn new(period: Duration, code: &'a dyn Code) -> Self {
        Self {
            period,
            code,
            session: Taking::None,
            pause: std::thread::sleep,
        }
    }

    /// The same, whose waits a test takes.
    #[cfg(test)]
    pub(crate) fn pausing(self, pause: fn(Duration)) -> Self {
        Self { pause, ..self }
    }

    /// Start the case's session on `boot`.
    pub(crate) fn begin(&mut self, link: &Link, boot: &Boot) {
        let refused = || {
            format!(
                "the sampler takes no period of {} us",
                self.period.as_micros()
            )
        };
        let Ok(period_micros) = u32::try_from(self.period.as_micros()) else {
            self.session = Taking::Lost(refused());
            return;
        };
        self.session = match link.call(boot, Start { period_micros }, ANSWER) {
            Ok(Started::Started) => Taking::Runs(Vec::new()),
            Ok(Started::Runs) => Taking::Lost("an earlier session runs still".to_owned()),
            Ok(Started::PeriodRefused) => Taking::Lost(refused()),
            Err(error) => Taking::Lost(format!("the image does not start it: {error}")),
        };
    }

    /// Take the ticks that wait: whether the session goes on.
    pub(crate) fn collect(&mut self, link: &Link, boot: &Boot) -> Option<Session> {
        let Taking::Runs(samples) = &mut self.session else {
            return None;
        };
        loop {
            match link.call(boot, Take, ANSWER) {
                Ok(Taken { ticks, session }) => {
                    samples.extend(ticks.iter().map(sample));
                    // A full answer says that more may wait.
                    if !ticks.is_full() || session != Session::Runs {
                        return Some(session);
                    }
                }
                Err(error) => {
                    self.session = Taking::Lost(error.to_string());
                    return None;
                }
            }
        }
    }

    /// End the case's session and count it.
    pub(crate) fn end(&mut self, link: &Link, boot: &Boot) -> Report {
        let account = self.last(link, boot);
        let session = core::mem::replace(&mut self.session, Taking::None);
        match (session, account) {
            (Taking::Runs(samples), Some(account)) => {
                Table::of(account, &samples, self.code).map_err(|error| error.to_string())
            }
            (Taking::Runs(_), None) => Err("the session did not end".to_owned()),
            (Taking::Lost(why), _) => Err(why),
            (Taking::None, _) => Err("no session was started".to_owned()),
        }
    }

    /// Whether a session of the case is still to be ended.
    pub(crate) fn is_open(&self) -> bool {
        !matches!(self.session, Taking::None)
    }

    /// Stop the session and take the rest of it.
    fn last(&mut self, link: &Link, boot: &Boot) -> Option<Account> {
        if !matches!(self.session, Taking::Runs(_)) {
            return None;
        }
        match link.call(boot, Stop, ANSWER) {
            Ok(Stopping::Asked | Stopping::NoSession) => {}
            Err(error) => {
                self.session = Taking::Lost(error.to_string());
                return None;
            }
        }
        for _ in 0..LAST_ANSWERS {
            match self.collect(link, boot)? {
                Session::Ended(account) => {
                    return Some(Account {
                        ticks: account.ticks,
                        missed: account.missed,
                    });
                }
                Session::Runs => (self.pause)(PAUSE),
                Session::None => return None,
            }
        }
        None
    }
}

fn sample(tick: &Tick) -> Sample {
    Sample {
        pc: Address::new(tick.pc),
        caller: tick.caller.map(Address::new),
        level: tick.level,
    }
}

/// The code a device runs: its image's two ELF files `elfs`, by their names,
/// and the pinned ROM of `chip`. Without the ROM its addresses have no name,
/// said on standard error.
pub(crate) fn code(
    root: &std::path::Path,
    chip: &str,
    elfs: &[(&'static str, std::path::PathBuf)],
) -> Result<Images, String> {
    let read = |path: &std::path::Path| {
        std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let mut files = Vec::new();
    for (name, path) in elfs {
        files.push((*name, read(path)?));
    }
    match oer_build_pins_artifacts::artifacts::fetched(root, chip, "rom") {
        Ok(path) => files.push(("rom", read(&path)?)),
        Err(error) => eprintln!("hil: the profile names no function of the ROM: {error}"),
    }
    let files: Vec<_> = files
        .iter()
        .map(|(name, elf)| NamedImage {
            name: if *name == "runtime" { "" } else { name },
            elf,
        })
        .collect();
    Images::read(&files).map_err(|error| error.to_string())
}
