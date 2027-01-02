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
pub mod laboratory;
mod select;
mod service;
mod taken;

use std::{
    path::PathBuf,
    process::ExitCode,
    rc::Rc,
    sync::{Mutex, MutexGuard, PoisonError},
};

use oer_board_device::Receipt;
use oer_board_identity::DeviceId;
use oer_build_image_bundle::ImageBundle;
use oer_lab_client::client::{Client, Running};
pub use oer_lab_model::ANY;
/// The lines by which a program works with a reference peer on its board's console.
pub use oer_lab_model::peer_line;

pub use choice::Asked;
use choice::{Choice, Laboratory, Lease};
use console::Console;
pub use select::{Listed, Now, Uses, table};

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
pub struct Program {
    pub parent: oer_host_os_process::Parent,
    /// The checkout, with the chips' profiles.
    pub root: PathBuf,
    /// What its lines begin with.
    pub name: &'static str,
    /// The command as it was typed: whoever waits for the board reads it.
    pub command: String,
}

/// The way that a command goes, for as long as it lasts.
pub struct Way {
    program: Program,
    choice: Choice,
}

/// The board that a command means.
pub struct Board {
    which: Which,
    uses: Uses,
}

enum Which {
    One(Listed),
    /// The first of these that comes free: which one is known once it is held.
    FirstFree(Vec<Listed>),
}

impl Board {
    /// Its name for a person: the stand file's, or its MAC.
    pub fn name(&self) -> &str {
        match &self.which {
            Which::One(board) => board.name(),
            Which::FirstFree(_) => "the first board that comes free",
        }
    }

    /// What it may turn out to be.
    fn boards(&self) -> &[Listed] {
        match &self.which {
            Which::One(board) => std::slice::from_ref(board),
            Which::FirstFree(boards) => boards,
        }
    }
}

impl Way {
    /// The way of `program`, which was told `asked`.
    ///
    /// # Errors
    /// There is none: the laboratory of this computer does not answer, or `--direct` stands inside a lease.
    pub fn choose(program: Program, asked: Asked) -> Result<Self> {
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

    /// The board that `named` names, the first that comes free where that is [`ANY`], or the only one that `uses`
    /// takes. It is not held yet: a command names it before it builds for minutes.
    ///
    /// # Errors
    /// There is none, or several.
    pub fn board(&self, named: Option<&str>, uses: Uses) -> Result<Board> {
        let command = &self.program.command;
        let which = match (self.choice, named) {
            (_, Some(ANY)) => Which::FirstFree(select::any(&self.boards()?, uses, command)?),
            (Choice::Direct(_), _) => {
                Which::One(select::select(&direct::boards()?, named, uses, command)?)
            }
            (Choice::Service, _) => Which::One(service::board(&self.program, named, uses)?),
        };
        Ok(Board { which, uses })
    }

    /// The board that is a scenario's one device under test, of `chips`: the one that `named` names, the first that
    /// comes free where that is [`ANY`], or the only one.
    /// The stand file says which of a laboratory's boards may be one.
    ///
    /// # Errors
    /// There is none, or several.
    pub fn device(&self, named: Option<&str>, chips: &'static [&'static str]) -> Result<Board> {
        let uses = Uses::Changes(chips);
        let which = match (self.choice, named) {
            (Choice::Direct(_), _) => return self.board(named, uses),
            (Choice::Service, Some(ANY)) => {
                let boards = service::under_test_now(&self.program)?;
                Which::FirstFree(select::any(&boards, uses, &self.program.command)?)
            }
            (Choice::Service, _) => Which::One(service::device(&self.program, named, chips)?),
        };
        Ok(Board { which, uses })
    }

    /// Whether this way has `boards` boards at once and what `beside` names: asked before a build of minutes.
    ///
    /// # Errors
    /// It has not, by the name of what it lacks.
    pub fn has(&self, boards: usize, beside: &Beside) -> Result<()> {
        match self.choice {
            Choice::Direct(_) => Ok(beside.alone(boards)?),
            Choice::Service => service::has(beside),
        }
    }

    /// Hold `board` until [`Held::end`].
    ///
    /// # Errors
    /// Somebody uses it, on the direct way: the service waits for its turn.
    pub fn hold(&self, board: &Board) -> Result<Held> {
        let (holding, boards) = self.holding(&[board], &Beside::default())?;
        let [board] = <[Listed; 1]>::try_from(boards).map_err(|_| "one board was asked for")?;
        Ok(self.held(board, &Rc::new(holding)))
    }

    /// Hold `boards` at once, and what stands `beside` them, until [`Session::end`].
    ///
    /// # Errors
    /// Those of [`Way::has`], or somebody uses one of them on the direct way.
    pub fn session(&self, boards: &[Board], beside: &Beside) -> Result<Session> {
        self.has(boards.len(), beside)?;
        let (holding, boards) = self.holding(&boards.iter().collect::<Vec<_>>(), beside)?;
        let holding = Rc::new(holding);
        Ok(Session {
            boards: boards
                .into_iter()
                .map(|board| self.held(board, &holding))
                .collect(),
            holding,
        })
    }

    fn held(&self, board: Listed, holding: &Rc<Holding>) -> Held {
        Held {
            program: self.program.clone(),
            name: board.name().to_owned(),
            mac: board.mac,
            holding: Rc::clone(holding),
        }
    }

    /// Hold `boards`: which they turned out to be, in their order.
    fn holding(&self, boards: &[&Board], beside: &Beside) -> Result<(Holding, Vec<Listed>)> {
        let names = boards.iter().map(|board| board.name());
        eprintln!(
            "{}: taking {}",
            self.program.name,
            names.collect::<Vec<_>>().join(", ")
        );
        let chosen = |board: &Board, now: &Listed| {
            if let Which::FirstFree(_) = board.which {
                eprintln!("{}: took {}", self.program.name, now.name());
            }
        };
        let laboratory = match self.choice {
            Choice::Direct(laboratory) => laboratory,
            Choice::Service => {
                let (client, held) = service::lease(&self.program, boards, beside)?;
                for (board, now) in boards.iter().zip(&held) {
                    chosen(board, now);
                }
                return Ok((Holding::Service(Mutex::new(client)), held));
            }
        };
        let [board] = boards else {
            return Err("the direct way holds one board".into());
        };
        let (now, held) = direct::first(board.boards(), |listed| {
            direct::Direct::hold((listed.name(), listed), board.uses, &self.program)
        })?;
        chosen(board, &now);
        let unseen = match laboratory {
            Laboratory::None => "",
            Laboratory::Installed => "; the laboratory does not see this run",
        };
        eprintln!(
            "{}: {} at {}, directly{unseen}",
            self.program.name,
            now.name(),
            now.port.as_deref().unwrap_or("no port yet")
        );
        Ok((Holding::Direct(held), vec![now]))
    }
}

/// What a session takes beside its boards.
#[derive(Clone, Debug, Default)]
pub struct Beside {
    /// The scenario that asks, by which the service knows how long one takes.
    pub scenario: Option<&'static str>,
    /// The equipment that a laboratory's stand file has to name.
    pub equipment: Vec<&'static str>,
    /// All that is claimed: the equipment, and the air as it is used.
    pub claims: Vec<laboratory::Claim>,
}

impl Beside {
    /// Whether a session with `boards` boards takes one board and nothing else, which is all that a computer without a
    /// laboratory has.
    fn alone(&self, boards: usize) -> std::result::Result<(), String> {
        let mut lacks = Vec::new();
        if boards > 1 {
            lacks.push(format!("{boards} boards at once"));
        }
        if self
            .claims
            .iter()
            .any(|claim| !self.equipment.contains(&claim.resource.as_str()))
        {
            lacks.push("the air".to_owned());
        }
        lacks.extend(self.equipment.iter().map(|name| format!("its {name}")));
        match lacks.is_empty() {
            true => Ok(()),
            false => Err(format!("this needs a laboratory: {}", lacks.join(", "))),
        }
    }
}

/// How a board is held: by this process, or by the service's lease.
enum Holding {
    Direct(direct::Direct),
    Service(Mutex<Client>),
}

fn lock(client: &Mutex<Client>) -> MutexGuard<'_, Client> {
    client.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Boards that are held together, with what stands beside them.
#[must_use = "its boards are held until its end is asked for"]
pub struct Session {
    boards: Vec<Held>,
    holding: Rc<Holding>,
}

impl Session {
    /// Its boards, in the order in which they were asked for.
    pub fn boards(&self) -> &[Held] {
        &self.boards
    }

    /// Run `operation` on the laboratory's equipment, which this session holds.
    ///
    /// # Errors
    /// There is no laboratory on this way, or the service did not begin it.
    pub fn start(&self, operation: laboratory::Operation) -> std::result::Result<Running, String> {
        match &*self.holding {
            Holding::Direct(_) => {
                Err("this way has no equipment beside its board: it needs a laboratory".to_owned())
            }
            Holding::Service(client) => lock(client).start(operation),
        }
    }

    /// Let all of it go. On the direct way the board is let go with the last value that names it.
    ///
    /// # Errors
    /// What the service left unavailable, or that nothing was heard of the end.
    pub fn end(&self) -> std::result::Result<(), String> {
        match &*self.holding {
            Holding::Direct(_) => Ok(()),
            Holding::Service(client) => lock(client).release().into_result(),
        }
    }
}

/// How a board is reset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reset {
    /// Over RTS of its USB.
    Rts,
    /// By the first way that the stand file names for it; over RTS where there is none.
    First,
    /// By the power of its hub's port, which a laboratory alone cuts.
    Power,
}

/// A board that this command holds. Nothing else does anything to one:
///
/// ```compile_fail,E0599
/// fn writes(board: &oer_lab_access::Board, bundle: &oer_build_image_bundle::ImageBundle) {
///     board.write("an-image", bundle);
/// }
/// ```
#[derive(Clone)]
#[must_use = "a board is held until its end is asked for"]
pub struct Held {
    program: Program,
    name: String,
    mac: DeviceId,
    holding: Rc<Holding>,
}

impl Held {
    /// Its name for a person: the stand file's, or its MAC.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Write `bundle`, called `image`, and start it: what was written.
    ///
    /// # Errors
    /// What the write came to. The board's receipt says that a write did not end.
    pub fn write(&self, image: &str, bundle: &ImageBundle) -> Result<Receipt> {
        match &*self.holding {
            Holding::Direct(direct) => direct.write(image, bundle),
            Holding::Service(client) => {
                let what = (image, bundle, false);
                let written = service::write(&self.program, &mut lock(client), &self.mac, what)?;
                Ok(written.receipt)
            }
        }
    }

    /// The same, unless the board runs `bundle` already by its receipt: whether it was written.
    ///
    /// # Errors
    /// Those of [`Held::write`].
    pub fn carry(&self, image: &str, bundle: &ImageBundle) -> Result<bool> {
        match &*self.holding {
            Holding::Direct(direct) => direct.carry(image, bundle),
            Holding::Service(client) => {
                let what = (image, bundle, true);
                let written = service::write(&self.program, &mut lock(client), &self.mac, what)?;
                Ok(written.written)
            }
        }
    }

    /// Its console.
    ///
    /// # Errors
    /// It did not open.
    pub fn console(&self, start: Start) -> std::result::Result<Console, String> {
        let reset = start == Start::Resets;
        match &*self.holding {
            Holding::Direct(direct) => direct.console(reset),
            Holding::Service(client) => {
                let board = self.mac.to_string();
                lock(client)
                    .start(laboratory::Operation::Console { board, reset })
                    .map(console::of_service)
            }
        }
    }

    /// Reset it into its image by `reset`: the line that its ROM said of it, if it said one.
    ///
    /// # Errors
    /// It was not reset.
    pub fn reset(&self, reset: Reset) -> Result<Option<String>> {
        use oer_lab_model::rom::ResetPath;
        match (&*self.holding, reset) {
            (Holding::Direct(_), Reset::Power) => Err(
                "no hub cuts this board's power on the direct way: unplug the board and plug it in"
                    .into(),
            ),
            (Holding::Direct(direct), Reset::Rts | Reset::First) => direct.reset(),
            (Holding::Service(_), _) => {
                let said = self.run(|board| laboratory::Operation::Reset {
                    board,
                    path: match reset {
                        Reset::Rts => Some(ResetPath::Rts),
                        Reset::First => None,
                        Reset::Power => Some(ResetPath::Power),
                    },
                })?;
                Ok(serde_json::from_value(said)?)
            }
        }
    }

    /// Look at it by its JTAG without a reset, for a board that stopped answering: the record of
    /// [`oer_board_device::examine::BoardExamination`].
    ///
    /// # Errors
    /// It was not looked at: this computer has no OpenOCD, say.
    pub fn examine(&self) -> Result<serde_json::Value> {
        match &*self.holding {
            Holding::Direct(direct) => direct.examine(),
            Holding::Service(_) => Ok(self.run(|board| laboratory::Operation::Examine { board })?),
        }
    }

    /// The result of the service's operation on this board.
    fn run(
        &self,
        operation: impl FnOnce(String) -> laboratory::Operation,
    ) -> std::result::Result<serde_json::Value, String> {
        match &*self.holding {
            Holding::Direct(_) => Err("this way has no service".to_owned()),
            Holding::Service(client) => {
                lock(client).run(operation(self.mac.to_string()), &mut std::io::sink(), None)
            }
        }
    }

    /// Let it go after work that answered `work`: the command's code, and what a person is told of an end that did not
    /// go well. The work's own failure is the command's.
    pub fn end(self, work: ExitCode) -> (ExitCode, Option<String>) {
        match &*self.holding {
            // It goes with this value, whatever the work came to.
            Holding::Direct(_) => (work, None),
            Holding::Service(client) => {
                let ended = lock(client).release();
                (ended.exit_code(work), ended.report())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use laboratory::{AIR, Claim};

    #[test]
    fn one_board_alone_needs_no_laboratory_and_all_else_is_named() {
        assert_eq!(Beside::default().alone(1), Ok(()));
        let radio = Beside {
            scenario: Some("wifi-port"),
            equipment: vec!["router"],
            claims: vec![Claim::exclusive("router"), Claim::exclusive(AIR)],
        };
        let lacks = radio.alone(2).unwrap_err();
        for part in ["laboratory", "2 boards", "the air", "router"] {
            assert!(lacks.contains(part), "{lacks}");
        }
        // One board that has the air is not alone either.
        let sends = Beside {
            claims: vec![Claim::shared(AIR)],
            ..Beside::default()
        };
        assert!(sends.alone(1).unwrap_err().contains("the air"));
    }
}
