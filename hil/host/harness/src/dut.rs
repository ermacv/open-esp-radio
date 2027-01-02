//! The device under test during the cases: its link and the board that
//! resets it. A reset closes the link, takes the first rung of the board's
//! ladder and opens the console again, so the cases see a new boot of the
//! same image. The new console answers also a device the rung did not
//! restart, so the reset counts only when another boot answers than the
//! last one seen, which outlives a link a failed reset dropped.
//!
//! A device that restarts by itself (the fatal path's software reset)
//! leaves USB and enumerates again: the console opened at once is the old
//! one, and its line closes. That close is the restart itself, so the
//! console is opened again, a bounded number of times, until another boot
//! answers.
//!
//! A link the device lets go takes its diagnostic lines and its counters
//! with it, so every link it lets go goes through [`Dut::let_go`], which
//! keeps them for the runner: the lines until it prints the case's notes,
//! the counters until it prints them at the end.

use std::time::Duration;

use oer_board_host_link::{Boot, Held, LineShown, Link, LinkError, Naming};

use crate::finish::Board;
use crate::run::Counts;

/// How the console of a stand's board is waited for after a reset or a
/// restart: a reset boot may take 10 s to say Hello; after a device's own
/// restart the console is opened again 20 times with 500 ms before each,
/// the bound of a USB re-enumeration (a stand board comes back on USB 1.6 s
/// after its power) many times over.
pub(crate) const RECONNECT: Reconnect = Reconnect {
    hello: Duration::from_secs(10),
    reopens: 20,
    pause: Duration::from_millis(500),
};

/// How a device's console is waited for after a reset or a restart.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reconnect {
    /// How long a new boot may take to say Hello.
    pub hello: Duration,
    /// How often the console is opened again after a device's own restart,
    /// and the pause before each.
    pub reopens: usize,
    pub pause: Duration,
}

pub(crate) struct Dut<'a> {
    link: Option<Link>,
    /// The lines that the runner has not taken yet, of the links let go too, in their order.
    said: Said,
    /// Gives each line its image, over the links as one console.
    naming: Naming,
    /// What every link let go counted.
    counts: Counts,
    /// The last boot seen while no link shows one.
    seen: Option<u64>,
    board: &'a dyn Board,
    image_crc32: u32,
    /// What the run's image was built with.
    built: oer_build_image_bundle::BuildChoice,
    reconnect: Reconnect,
    /// The functions of the images the board runs, which name an
    /// examination's addresses.
    images: &'a [oer_board_host_link::Functions],
    /// What the numbers of the image's log stand for.
    texts: Option<&'a oer_build_image_bundle::texts::Texts>,
    /// What the device was found in after a boot that said no Hello, not
    /// taken by the runner yet.
    records: Vec<serde_json::Value>,
    /// The profile of each case, when the run asks for it.
    profile: Option<crate::profile::Profile<'a>>,
    /// The bounds of the image's stacks; none: they are not asked for.
    bounds: Option<crate::stacks::Bounds>,
    /// What its clock said last.
    clocks: crate::clocks::Clocks,
    /// The interrupts without a handler that are accounted for on its boot.
    unserved: crate::unserved::Accounted,
    /// What the case's stacks came to so far.
    judged: crate::stacks::Judged,
}

/// How long a device that answered a console opened anew is given to
/// answer `base::GetLinkHealth`.
const LINK_HEALTH_TIMEOUT: Duration = Duration::from_secs(5);

impl<'a> Dut<'a> {
    /// The device on `link` of `board`, running the image of `image_crc32`
    /// built with `built`, whose console is waited for as `reconnect` says.
    pub(crate) fn new(
        link: Option<Link>,
        board: &'a dyn Board,
        image_crc32: u32,
        built: oer_build_image_bundle::BuildChoice,
        reconnect: Reconnect,
    ) -> Self {
        Self {
            link,
            said: Said::default(),
            naming: Naming::default(),
            counts: Counts::default(),
            seen: None,
            board,
            image_crc32,
            built,
            reconnect,
            images: &[],
            texts: None,
            records: Vec::new(),
            profile: None,
            bounds: None,
            clocks: crate::clocks::Clocks::default(),
            unserved: crate::unserved::Accounted::default(),
            judged: crate::stacks::Judged::default(),
        }
    }

    /// Ask it for its time on `boot`, beside this computer's `clock`, where it is asked for its stacks too.
    pub(crate) fn ask_clock(&mut self, boot: &Boot, clock: &dyn oer_host_os_clock::WaitClock) {
        if let (Some(_), Some(link)) = (&self.bounds, &self.link) {
            self.judged.clocks(self.clocks.ask(link, boot, clock));
        }
    }

    /// The device, whose stacks are held to `bounds` at the end of each case.
    pub(crate) fn with_bounds(self, bounds: crate::stacks::Bounds) -> Self {
        Self {
            bounds: Some(bounds),
            ..self
        }
    }

    /// What the stacks of the case that ends came to; none where they are not asked for.
    pub(crate) fn take_judged(&mut self) -> Option<crate::stacks::Judged> {
        self.bounds.as_ref()?;
        Some(std::mem::take(&mut self.judged))
    }

    /// The device, each of whose cases is profiled.
    pub(crate) fn with_profile(self, profile: Option<crate::profile::Profile<'a>>) -> Self {
        Self { profile, ..self }
    }

    /// Start the profile of the case that begins on `boot`.
    pub(crate) fn begin_profile(&mut self, boot: &Boot) {
        if let (Some(profile), Some(link)) = (&mut self.profile, &self.link) {
            profile.begin(link, boot);
        }
    }

    /// End it, on the boot it began on.
    pub(crate) fn end_profile(&mut self, boot: &Boot) -> Option<crate::profile::Report> {
        match (&mut self.profile, &self.link) {
            (Some(profile), Some(link)) if profile.is_open() => Some(profile.end(link, boot)),
            _ => None,
        }
    }

    /// The texts of the image it runs, if they were read.
    pub(crate) const fn texts(&self) -> Option<&'a oer_build_image_bundle::texts::Texts> {
        self.texts
    }

    /// The functions of its image's ELF files.
    pub(crate) const fn images(&self) -> &'a [oer_board_host_link::Functions] {
        self.images
    }

    /// The device, whose addresses of code are named by `images`.
    pub(crate) fn with_images(self, images: &'a [oer_board_host_link::Functions]) -> Self {
        Self { images, ..self }
    }

    /// The device, the lines of whose log are shown by `texts`.
    pub(crate) fn with_texts(
        self,
        texts: Option<&'a oer_build_image_bundle::texts::Texts>,
    ) -> Self {
        Self { texts, ..self }
    }

    /// Take over what `link` heard of the device since the last time.
    fn listen(&mut self, link: &Link) {
        let notes = link.take_notes();
        self.said.lost = self.said.lost.saturating_add(notes.lost);
        let mut lines = Vec::new();
        for noted in notes.said {
            self.naming.take(noted, &mut lines);
        }
        self.show(&lines);
    }

    /// Put `lines` behind those that were said, as text.
    fn show(&mut self, lines: &[oer_board_host_link::Heard]) {
        let tables = match self.texts.map(|texts| texts.tables()) {
            Some(Ok(tables)) => tables,
            // Then the lines are their numbers.
            Some(Err(_)) | None => Vec::new(),
        };
        let texts: Vec<_> = tables
            .iter()
            .map(|(name, entries)| oer_protocols_host_link_line::Texts {
                name: *name,
                entries,
            })
            .collect();
        let held = Held {
            texts: &texts,
            looked: "the texts.json of the image built for this run",
            functions: self.images,
        };
        // Which program runs the runner tells by itself.
        let lines = lines.iter().filter(|heard| !heard.is_a_hello());
        let lines = lines.map(|heard| heard.told(&held));
        self.said.lines.extend(lines);
    }

    /// What the device was found in after each boot that said no Hello
    /// since the last call: for the run's result, beside the failure.
    pub(crate) fn take_records(&mut self) -> Vec<serde_json::Value> {
        std::mem::take(&mut self.records)
    }

    /// After `what` gave no Hello on any ask: before anything resets the
    /// board, open its console anew and ask the image; a board that
    /// answers is alive (its link's counters, `base::GetLinkHealth`, say
    /// what it wrote and dropped); one that does not is examined by its
    /// JTAG (`Board::examine`), its addresses named by the run's images.
    /// The record is kept for the run's result.
    fn record_no_hello(&mut self, what: &str) {
        let reopened = self.board.connect().map(|link| {
            let answered = link.boot(self.reconnect.hello);
            (link, answered)
        });
        let record = match reopened {
            Ok((link, Ok(boot))) => {
                // Asked, it says who it is: a later reset has to leave this boot.
                self.seen = Some(boot.boot_id);
                let health = link
                    .call(
                        &boot,
                        oer_protocols_host_link_wire::base::GetLinkHealth,
                        LINK_HEALTH_TIMEOUT,
                    )
                    .map(|health| {
                        serde_json::json!({
                            "tx_frames": health.tx_frames,
                            "tx_dropped": health.tx_dropped,
                            "rx_frames": health.rx_frames,
                        })
                    })
                    .unwrap_or_else(|error| serde_json::json!({ "error": format!("{error:?}") }));
                self.let_go(link);
                serde_json::json!({
                    "after": what,
                    "reopened": { "boot": format!("{:016x}", boot.boot_id), "link_health": health },
                })
            }
            reopened => {
                let reason = match reopened {
                    Ok((link, Err(error))) => {
                        self.let_go(link);
                        error.to_string()
                    }
                    Err(error) => error,
                    Ok((link, Ok(_))) => {
                        self.let_go(link);
                        String::new()
                    }
                };
                let examination = self
                    .board
                    .examine()
                    .map(|examination| crate::examine::named(examination, self.images))
                    .unwrap_or_else(|error| serde_json::json!({ "error": error }));
                serde_json::json!({
                    "after": what,
                    "reopened": { "error": reason },
                    "examination": examination,
                })
            }
        };
        self.records.push(record);
    }

    pub(crate) fn image_crc32(&self) -> u32 {
        self.image_crc32
    }

    /// The last boot seen, also after a failed reset dropped its link.
    pub(crate) fn last_boot(&self) -> Option<u64> {
        self.link
            .as_ref()
            .and_then(Link::running_boot_id)
            .or(self.seen)
    }

    pub(crate) fn into_link(self) -> Option<Link> {
        self.link
    }

    /// What the device said and nobody took yet, in its order: over the links let go, then over
    /// the running one.
    pub(crate) fn take_said(&mut self) -> Said {
        self.listen_now();
        // Nobody waits any longer for the name of an image.
        let mut lines = Vec::new();
        self.naming.settle(&mut lines);
        self.show(&lines);
        std::mem::take(&mut self.said)
    }

    /// Take over what the running link heard, if there is one.
    fn listen_now(&mut self) {
        if let Some(link) = self.link.take() {
            self.listen(&link);
            self.link = Some(link);
        }
    }

    /// What every link of the device counted: those let go and the running
    /// one.
    pub(crate) fn counts(&self) -> Counts {
        let mut counts = self.counts.clone();
        if let Some(link) = &self.link {
            counts.add(&link.health());
        }
        counts
    }

    /// Let `link` go, keeping its diagnostic lines and its counters for the
    /// runner. Every link the device lets go goes through here.
    fn let_go(&mut self, link: Link) {
        self.listen(&link);
        self.counts.add(&link.health());
    }

    /// Let the running link go, if there is one.
    fn let_go_running(&mut self) {
        if let Some(link) = self.link.take() {
            self.let_go(link);
        }
    }
}

/// What a device said beside its answers.
#[derive(Debug, Default)]
pub(crate) struct Said {
    pub(crate) lines: Vec<LineShown>,
    /// Lines displaced before they were taken.
    pub(crate) lost: u64,
}

/// Why the boot that a case was to go on with is not there, each with what was seen.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum NoBoot {
    /// The device did not restart: the boot that it was to leave answers again.
    SameBoot(String),
    /// It runs another boot than the one that was to go on.
    AnotherBoot(String),
    /// The board, its console or its image: nothing of what the device did.
    NotReached(String),
}

impl From<String> for NoBoot {
    fn from(why: String) -> Self {
        Self::NotReached(why)
    }
}

impl std::fmt::Display for NoBoot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::SameBoot(why) | Self::AnotherBoot(why) | Self::NotReached(why)) = self;
        formatter.write_str(why)
    }
}

/// What a case's context needs of the device under test.
pub(crate) trait Device {
    /// The link, while the device answers on one.
    fn link(&self) -> Option<&Link>;
    /// Reset the device and return its new boot of the built image.
    fn reset(&mut self) -> Result<Boot, NoBoot>;
    /// Cycle the board's power and return the new boot of the built image.
    fn power_cycle(&mut self) -> Result<Boot, NoBoot>;
    /// Return the new boot of the built image the device started by itself
    /// after the boot `left`, without a reset of the board. Its console is left alone for
    /// `unread` first.
    fn follow_restart(&mut self, left: u64, unread: Duration) -> Result<Boot, NoBoot>;
    /// Open the console again, which the device took off USB and put back, on the boot `on`,
    /// which runs on.
    fn console_returned(&mut self, on: u64) -> Result<Boot, NoBoot>;
    /// The device's lines of the case so far. The runner prints them after it.
    fn heard(&mut self) -> &[LineShown];
    /// What the image the device runs was built with.
    fn built(&self) -> &oer_build_image_bundle::BuildChoice;
    /// The functions and the instructions of its image's ELF files.
    fn functions(&self) -> &[oer_board_host_link::Functions];
    /// Ask for the time of `boot` beside `clock`, how deep the stacks went, and which interrupts nobody serves, before
    /// it is left.
    fn ask_at_the_end(&mut self, boot: &Boot, clock: &dyn oer_host_os_clock::WaitClock);
    /// The case raises `line` of `hart` on `boot`, which nobody serves.
    fn expects_unserved(&mut self, boot: &Boot, hart: usize, line: u8);
    /// End the case's profile, for a case that judges it.
    fn profile(&mut self, boot: &Boot) -> Option<crate::profile::Report>;
    /// Begin it anew, for a case of which a part is asked.
    fn profile_from_here(&mut self, boot: &Boot);
    /// Let the link go and the scenario's guest onto the board: its console.
    fn guest(&mut self) -> Result<Box<dyn crate::guest::Wire>, String>;
    /// Return the new boot of the built image, which is written again behind a guest.
    fn own_again(&mut self) -> Result<Boot, NoBoot>;
}

impl Device for Dut<'_> {
    fn link(&self) -> Option<&Link> {
        self.link.as_ref()
    }

    fn built(&self) -> &oer_build_image_bundle::BuildChoice {
        &self.built
    }

    fn functions(&self) -> &[oer_board_host_link::Functions] {
        self.images
    }

    fn ask_at_the_end(&mut self, boot: &Boot, clock: &dyn oer_host_os_clock::WaitClock) {
        self.ask_clock(boot, clock);
        if let (Some(bounds), Some(link)) = (&self.bounds, &self.link) {
            self.judged.ask(bounds, &mut self.unserved, link, boot);
        }
    }

    fn expects_unserved(&mut self, boot: &Boot, hart: usize, line: u8) {
        self.unserved.expect(boot.boot_id, hart, line);
    }

    fn profile(&mut self, boot: &Boot) -> Option<crate::profile::Report> {
        self.end_profile(boot)
    }

    fn profile_from_here(&mut self, boot: &Boot) {
        // One that was lost is told by its end: the next begins as if it had not been.
        if self.end_profile(boot).is_some() {
            self.begin_profile(boot);
        }
    }

    fn reset(&mut self) -> Result<Boot, NoBoot> {
        let previous = self.last_boot();
        self.seen = previous;
        // The rung needs the console the link holds.
        self.let_go_running();
        self.board.reset()?;
        self.reconnect(previous, "the reset")
    }

    fn guest(&mut self) -> Result<Box<dyn crate::guest::Wire>, String> {
        self.seen = self.last_boot();
        // The write needs the console the link holds.
        self.let_go_running();
        self.board.takes_its_guest()
    }

    fn own_again(&mut self) -> Result<Boot, NoBoot> {
        let previous = self.last_boot();
        self.board.takes_its_own()?;
        let what = "the guest";
        let (link, answered) = self.reopen(what)?;
        self.take(link, answered, previous, what)
    }

    fn power_cycle(&mut self) -> Result<Boot, NoBoot> {
        let previous = self.last_boot();
        self.seen = previous;
        self.let_go_running();
        self.board.power_cycle()?;
        // The board enumerates anew, as after its own restart.
        let what = "the power cycle";
        let (link, answered) = self.reopen(what)?;
        self.take(link, answered, previous, what)
    }

    fn heard(&mut self) -> &[LineShown] {
        self.listen_now();
        &self.said.lines
    }

    fn console_returned(&mut self, on: u64) -> Result<Boot, NoBoot> {
        self.let_go_running();
        let what = "the console's return";
        let (link, answered) = self.reopen(what)?;
        let boot = self.take(link, answered, None, what)?;
        if boot.boot_id == on {
            Ok(boot)
        } else {
            Err(NoBoot::AnotherBoot(format!(
                "after {what} another boot answered: {:016x}, not {on:016x}",
                boot.boot_id
            )))
        }
    }

    fn follow_restart(&mut self, left: u64, unread: Duration) -> Result<Boot, NoBoot> {
        // The console may have stayed through the reset, and the link have heard the new
        // boot on it: what the restart is told by is the boot the case was on.
        self.seen = self.last_boot();
        let what = "the device's restart";
        let link = self.link.take();
        if let Some(link) = link {
            // The console stayed, and the start behind the restart speaks on it: to open it
            // again would lose what that start says meanwhile.
            let speaks = unread.is_zero() && matches!(link.left(left, Duration::ZERO), Ok(Some(_)));
            if speaks {
                let answered = link.boot(self.reconnect.hello);
                if !matches!(answered, Err(LinkError::Transport(_))) {
                    return self.take(link, answered, Some(left), what);
                }
                self.seen = link.running_boot_id().or(self.seen);
            }
            self.let_go(link);
        }
        std::thread::sleep(unread);
        let (link, answered) = self.reopen(what)?;
        self.take(link, answered, Some(left), what)
    }
}

impl Dut<'_> {
    /// The boot the opened link shows, or a new link where its line closed: the first start of
    /// an image may be the reset of the whole chip that the program before it asked for, which
    /// takes the board off USB.
    pub(crate) fn opened(&mut self) -> Result<Boot, String> {
        let link = self
            .link
            .as_ref()
            .ok_or("the device under test has no link")?;
        let mut answered = link.boot(self.reconnect.hello);
        if let Err(LinkError::Transport(_)) = &answered {
            self.let_go_running();
            let link;
            (link, answered) = self.reopen("the opening")?;
            self.link = Some(link);
        }
        answered.map_err(|error| error.to_string())
    }

    /// Open the console again, a bounded number of times with a pause before
    /// each, until one answers anything but a closed line: a board away from
    /// USB has no console to open yet, and a line that closes is the old
    /// console's. The link, and what it answered.
    fn reopen(&mut self, what: &str) -> Result<(Link, Result<Boot, LinkError>), String> {
        let mut last = String::from("no reopening was made");
        for _ in 0..self.reconnect.reopens {
            let link = match self.board.connect() {
                Ok(link) => link,
                Err(error) => {
                    last = error;
                    std::thread::sleep(self.reconnect.pause);
                    continue;
                }
            };
            let answered = link.boot(self.reconnect.hello);
            if let Err(error @ LinkError::Transport(_)) = &answered {
                self.seen = link.running_boot_id().or(self.seen);
                last = error.to_string();
                self.let_go(link);
                std::thread::sleep(self.reconnect.pause);
                continue;
            }
            return Ok((link, answered));
        }
        Err(format!(
            "after {what}: no console answered within {} reopenings: {last}",
            self.reconnect.reopens
        ))
    }

    /// Open the console again and take the boot that answers: it counts only
    /// when another boot answers than `previous` and runs the built image.
    fn reconnect(&mut self, previous: Option<u64>, what: &str) -> Result<Boot, NoBoot> {
        let link = self.board.connect()?;
        let answered = link.boot(self.reconnect.hello);
        self.take(link, answered, previous, what)
    }

    /// Take the boot that answered on `link`: it counts only when another
    /// boot answers than `previous` and runs the built image.
    fn take(
        &mut self,
        link: Link,
        answered: Result<Boot, LinkError>,
        previous: Option<u64>,
        what: &str,
    ) -> Result<Boot, NoBoot> {
        self.seen = link.running_boot_id().or(self.seen);
        let boot = match answered {
            Ok(boot) => boot,
            Err(error) => {
                self.let_go(link);
                if error == LinkError::NoHello {
                    self.record_no_hello(what);
                    return Err(NoBoot::NotReached(format!(
                        "after {what}: {error} (the board's record is in the run's result)"
                    )));
                }
                return Err(NoBoot::NotReached(format!("after {what}: {error}")));
            }
        };
        if previous == Some(boot.boot_id) {
            // The device runs on: its link serves the cases that follow.
            self.link = Some(link);
            return Err(NoBoot::SameBoot(format!(
                "{what} did not restart the device: boot {:016x} answered again",
                boot.boot_id
            )));
        }
        if boot.hello.image != self.image_crc32 {
            self.let_go(link);
            return Err(NoBoot::NotReached(format!(
                "after {what} the board runs image {:08x}, not the built {:08x}",
                boot.hello.image, self.image_crc32
            )));
        }
        self.link = Some(link);
        Ok(boot)
    }
}
#[cfg(test)]
mod tests;
