//! The way to a board, for a program that works on one: the board's own port, or the laboratory's service.
//!
//! A command chooses once, as it begins ([`Way::choose`]), and works the same on either: it names its board
//! ([`Way::board`]), holds it ([`Way::hold`]), and does to it what a [`Held`] can. What a lease, a claim or an owner
//! is stays in here, so a program knows of the laboratory by this package alone.
//!
//! **On a computer without a laboratory nothing is asked of a person**: the way is direct. **Where one is
//! installed, nobody goes past it by accident**: a service that does not answer is a refusal, which names what to
//! do and `--direct`.
//!
//! **Both ways hold the board** ([`oer_board_device::hold`]) from before the first act on it to behind the last, and
//! each sees the other's hold.
#![forbid(unsafe_code)]

pub mod choice;
pub mod console;
mod direct;
mod select;
mod service;
mod taken;

use std::path::Path;

use oer_board_device::Receipt;
use oer_build_image_bundle::ImageBundle;

pub use choice::Asked;
use choice::{Choice, Laboratory, Lease};
use console::Console;
pub use select::{Listed, Uses, table};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// What a console's opening does to its board.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Start {
    /// Nothing.
    Joins,
    /// It resets it into its image, whose first octets are heard.
    Resets,
}

/// The program that asks.
#[derive(Clone)]
pub struct Program<'a> {
    pub parent: oer_os_process::Parent,
    /// The checkout, with the chips' profiles.
    pub root: &'a Path,
    /// What its lines begin with.
    pub name: &'static str,
    /// The command as it was typed: whoever waits for the board reads it.
    pub command: String,
}

/// The way that a command goes, for as long as it lasts.
pub struct Way<'a> {
    program: Program<'a>,
    choice: Choice,
}

/// A board that a command named.
pub struct Board {
    listed: Listed,
    uses: Uses,
}

impl Board {
    /// Its name for a person: the stand file's, or its MAC.
    pub fn name(&self) -> &str {
        self.listed
            .id
            .as_deref()
            .unwrap_or_else(|| self.listed.mac.as_str())
    }
}

impl<'a> Way<'a> {
    /// The way of `program`, which was told `asked`.
    ///
    /// # Errors
    /// There is none: the laboratory of this computer does not answer, or `--direct` stands inside a lease.
    pub fn choose(program: Program<'a>, asked: Asked) -> Result<Self> {
        let lease = match std::env::var_os(oer_lab_client::protocol::LEASE_ENV) {
            Some(_) => Lease::Inside,
            None => Lease::Outside,
        };
        let choice = choice::choose(asked, lease, service::laboratory()?, || {
            service::hello(&program.command)
        })?;
        Ok(Self { program, choice })
    }

    /// The attached boards. None is reset for it.
    ///
    /// # Errors
    /// They could not be read.
    pub fn boards(&self) -> Result<Vec<Listed>> {
        match self.choice {
            Choice::Direct(_) => direct::boards(),
            Choice::Service => service::boards(&self.program),
        }
    }

    /// The board that `named` names, or the only one that `uses` takes. It is not held yet: a command names it before
    /// it builds for minutes.
    ///
    /// # Errors
    /// There is none, or several.
    pub fn board(&self, named: Option<&str>, uses: Uses) -> Result<Board> {
        let listed = match self.choice {
            Choice::Direct(_) => select::select(&direct::boards()?, named, uses)?,
            Choice::Service => service::board(&self.program, named, uses)?,
        };
        Ok(Board { listed, uses })
    }

    /// Hold `board` until [`Held::end`].
    ///
    /// # Errors
    /// Somebody uses it, on the direct way: the service waits for its turn.
    pub fn hold(&self, board: &Board) -> Result<Held<'_>> {
        let to = match self.choice {
            Choice::Direct(laboratory) => {
                let held = direct::Direct::hold(
                    (board.name(), &board.listed),
                    board.uses,
                    &self.program.command,
                    self.program.root,
                )?;
                let unseen = match laboratory {
                    Laboratory::None => "",
                    Laboratory::Installed => "; the laboratory does not see this run",
                };
                eprintln!(
                    "{}: {} at {}, directly{unseen}",
                    self.program.name,
                    board.name(),
                    board.listed.port.as_deref().unwrap_or("no port yet")
                );
                To::Direct(held)
            }
            Choice::Service => To::Service(service::Lent::hold(&self.program, &board.listed)?),
        };
        Ok(Held {
            program: &self.program,
            to,
        })
    }
}

/// A board that this command holds. Nothing else does anything to one:
///
/// ```compile_fail,E0599
/// fn writes(board: &oer_lab_access::Board, bundle: &oer_build_image_bundle::ImageBundle) {
///     board.write("an-image", bundle);
/// }
/// ```
#[must_use = "a board is held until its end is asked for"]
pub struct Held<'a> {
    program: &'a Program<'a>,
    to: To,
}

enum To {
    Direct(direct::Direct),
    Service(service::Lent),
}

impl Held<'_> {
    /// Write `bundle`, called `image`, and start it: what was written.
    ///
    /// # Errors
    /// What the write came to. The board's receipt says that a write did not end.
    pub fn write(&mut self, image: &str, bundle: &ImageBundle) -> Result<Receipt> {
        match &mut self.to {
            To::Direct(direct) => direct.write(image, bundle),
            To::Service(lent) => lent.write(self.program, image, bundle),
        }
    }

    /// Its console.
    ///
    /// # Errors
    /// It did not open.
    pub fn console(&mut self, start: Start) -> std::result::Result<Console, String> {
        let resets = start == Start::Resets;
        match &mut self.to {
            To::Direct(direct) => direct.console(resets),
            To::Service(lent) => lent.console(resets),
        }
    }

    /// Reset it into its image: the line that its ROM said of it, if it said one.
    ///
    /// # Errors
    /// It was not reset.
    pub fn reset(&mut self) -> Result<Option<String>> {
        match &mut self.to {
            To::Direct(direct) => direct.reset(),
            To::Service(lent) => lent.reset(),
        }
    }

    /// Let it go after work that answered `work`: the command's code, and what a person is told of an end that did not
    /// go well. The work's own failure is the command's.
    pub fn end(self, work: std::process::ExitCode) -> (std::process::ExitCode, Option<String>) {
        let ended = match self.to {
            // The kernel lets it go with the process, whatever this came to.
            To::Direct(direct) => return (work, direct.end().err()),
            To::Service(lent) => lent.end(),
        };
        (ended.exit_code(work), ended.report())
    }
}
