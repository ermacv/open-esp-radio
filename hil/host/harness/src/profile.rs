//! The profile of each case: which functions the device's hart was in while
//! the case ran, for an image that serves `profile/sampler`.
//!
//! The image tells its ticks by a stream while the case runs, and the link keeps them
//! ([`WINDOW`]) until the case has ended. Ticks that find no room on the device are counted by
//! the image, and the table says them.

use std::num::NonZeroU16;
use std::time::Duration;

use oer_analysis_profile::{Account, Code, Images, NamedImage, Sample, Table};
use oer_board_host_link::{Boot, Link, Stream};
use oer_hil_services_profile::sampler::{Session, Start, Started, Stop, Stopping, Tick, Told};
use oer_portable_values_address_space::Address;

/// A request of the profile: answered in the step that reads it. And the wait for the next of
/// the last ticks: a session ends at its next tick.
const ANSWER: Duration = Duration::from_secs(2);
/// The events that may come before the case ends and they are taken: of a tick each 250 us, those
/// of some eight minutes.
const WINDOW: NonZeroU16 = NonZeroU16::MAX;

/// The profile of one device's cases.
pub(crate) struct Profile<'a> {
    period: Duration,
    code: &'a dyn Code,
    session: Taking,
}

/// The session of the case that runs.
enum Taking {
    None,
    Runs(Stream<Start>),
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
        }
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
        self.session = match link.open(boot, Start { period_micros }, WINDOW, ANSWER) {
            Ok((Started::Started, ticks)) => Taking::Runs(ticks),
            Ok((Started::Runs, _)) => Taking::Lost("an earlier session runs still".to_owned()),
            Ok((Started::PeriodRefused, _)) => Taking::Lost(refused()),
            Err(error) => Taking::Lost(format!("the image does not start it: {error}")),
        };
    }

    /// End the case's session and count it.
    pub(crate) fn end(&mut self, link: &Link, boot: &Boot) -> Report {
        match core::mem::replace(&mut self.session, Taking::None) {
            Taking::Runs(ticks) => {
                let (account, samples) = last(link, boot, ticks)?;
                Table::of(account, &samples, self.code).map_err(|error| error.to_string())
            }
            Taking::Lost(why) => Err(why),
            Taking::None => Err("no session was started".to_owned()),
        }
    }

    /// Whether a session of the case is still to be ended.
    pub(crate) fn is_open(&self) -> bool {
        !matches!(self.session, Taking::None)
    }
}

/// Stop the session and take its ticks to its account.
fn last(
    link: &Link,
    boot: &Boot,
    mut ticks: Stream<Start>,
) -> Result<(Account, Vec<Sample>), String> {
    let said = |error: oer_board_host_link::CallError| error.to_string();
    // One that ran out by itself has its account in the stream as well.
    let (Stopping::Asked | Stopping::NoSession) = link.call(boot, Stop, ANSWER).map_err(said)?;
    let mut samples = Vec::new();
    while let Some(event) = link.next(boot, &mut ticks, ANSWER).map_err(said)? {
        let Told { ticks, session } = event.read().map_err(said)?;
        samples.extend(ticks.iter().map(sample));
        if let Session::Ended(account) = session {
            let account = Account {
                ticks: account.ticks,
                missed: account.missed,
            };
            return Ok((account, samples));
        }
    }
    Err("the session did not end".to_owned())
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
