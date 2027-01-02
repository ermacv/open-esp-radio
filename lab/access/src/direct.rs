//! The direct way: this process opens the board's own port.
//!
//! It is what the service does for a board without its laboratory: no hub, no ladder of resets, no journal. The
//! board's receipt is kept by the same write, so the service knows a board that was written past it.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use oer_board_device::{
    Receipt, console, device, discovery, examine, flash,
    hold::{Files, Hold, Holds, NotHeld},
    image::{self, Start, Store, Transport},
    port::{Port, retrying},
    reset,
};
use oer_board_identity::DeviceId;
use oer_build_chip_profile::Profile;
use oer_build_image_bundle::ImageBundle;
use oer_lab_model::Stand;

use crate::{
    Program, Result,
    console::{Console, of_port},
    select::{Listed, Now, Uses, who_holds},
    taken,
};

/// How long a board's port may take to return after a reset.
const REATTACH: Duration = Duration::from_secs(10);
/// How long a returned port may take until this user may open it: udev gives it to its group a moment later.
const PORT_ACCESS: Duration = Duration::from_secs(3);
/// How long a reset's console is read for the ROM's line.
const BANNER: Duration = Duration::from_secs(2);

/// The boards of this computer, with the names of a stand file where there is one.
///
/// # Errors
/// The ports or the stand file could not be read.
pub(crate) fn boards() -> Result<Vec<Listed>> {
    let stand = stand()?;
    let mut boards = Vec::new();
    for port in discovery::attached()? {
        let Some(mac) = port.mac else {
            continue;
        };
        let entry = stand
            .as_ref()
            .and_then(|stand| stand.board_by_mac(mac.as_str()));
        let chip = match entry {
            Some(entry) => Some(entry.chip.clone()),
            None => device::known_chip(&oer_host_os_files::Host, &mac)?,
        };
        boards.push(Listed {
            id: entry.map(|entry| entry.id.clone()),
            mac,
            chip,
            port: Some(port.port),
            // Who holds it says so as it is asked for.
            now: Now::Free,
        });
    }
    Ok(boards)
}

/// The stand file, if this user has one.
fn stand() -> Result<Option<Stand>> {
    use oer_host_os_files::FileSystem as _;
    let path = oer_lab_model::path()?;
    match oer_host_os_files::Host.kind(&path)? {
        Some(_) => Ok(Some(Stand::load(&oer_host_os_files::Host, &path)?)),
        None => Ok(None),
    }
}

/// The first of `boards` that `hold` has, passing over those that are used or of another chip.
///
/// # Errors
/// There is none: who uses each; or one could not be asked.
pub(crate) fn first<T>(
    boards: &[Listed],
    mut hold: impl FnMut(&Listed) -> std::result::Result<T, NotHad>,
) -> Result<(Listed, T)> {
    let mut used = Vec::new();
    let mut other = None;
    for board in boards {
        match hold(board) {
            Ok(held) => return Ok((board.clone(), held)),
            Err(NotHad::Used(by)) => used.push(Listed {
                now: Now::Used(by),
                ..board.clone()
            }),
            Err(NotHad::Other(why)) => other = Some(why),
            Err(NotHad::Failed(why)) => return Err(why),
        }
    }
    match (used.is_empty(), other) {
        (true, Some(why)) => Err(why.into()),
        _ => Err(format!("{}\nrun this again once one is let go", who_holds(&used)).into()),
    }
}

/// A board that this process holds. The kernel lets it go with this value, or with the process.
pub(crate) struct Direct {
    _hold: Hold,
    mac: DeviceId,
    /// Its chip, once anything asked for it.
    chip: Option<String>,
    /// Under whom OpenOCD starts.
    parent: oer_host_os_process::Parent,
    /// What the command was, for the receipt.
    command: String,
    root: PathBuf,
}

/// Why a board is not held.
#[derive(Debug)]
pub(crate) enum NotHad {
    /// Somebody uses it, by name.
    Used(String),
    /// Its ROM said a chip that the command does not take.
    Other(String),
    Failed(Box<dyn std::error::Error + Send + Sync>),
}

/// Hold `mac` in `holds` for `command`.
///
/// # Errors
/// Somebody uses it, by name.
pub(crate) fn held(
    holds: &dyn Holds,
    name: &str,
    mac: &DeviceId,
    command: &str,
) -> std::result::Result<Hold, NotHad> {
    let by = format!("`{command}` (process {})", std::process::id());
    holds.hold(mac, &by).map_err(|why| match why {
        NotHeld::Taken { by } => NotHad::Used(by),
        NotHeld::Unknown(why) => {
            NotHad::Failed(format!("whether board {name} is used is not known: {why}").into())
        }
    })
}

impl Direct {
    /// `board`, called `name`, held for `program`'s command; its ROM is asked for its chip where nobody knows it and `uses`
    /// asks for one.
    pub(crate) fn hold(
        (name, board): (&str, &Listed),
        uses: Uses,
        program: &Program,
    ) -> std::result::Result<Self, NotHad> {
        let root = program.root.as_path();
        let holds = Files::open().map_err(NotHad::Failed)?;
        let mut direct = Self {
            _hold: held(&holds, name, &board.mac, &program.command)?,
            mac: board.mac.clone(),
            chip: board.chip.clone(),
            parent: program.parent,
            command: program.command.clone(),
            root: root.to_owned(),
        };
        if let (Uses::Changes(_), None) = (uses, &board.chip) {
            let chip = direct.asked(root).map_err(NotHad::Failed)?;
            if !uses.takes(Some(&chip)) {
                return Err(NotHad::Other(uses.refuses(name, &chip)));
            }
            direct.chip = Some(chip);
        }
        Ok(direct)
    }

    /// Its chip, as its ROM says it; it is remembered.
    fn asked(&self, root: &Path) -> Result<String> {
        let espflash = flash::detect(&self.port()?)?;
        let chip = Profile::all(&oer_host_os_files::Host, root)?
            .into_iter()
            .find(|profile| profile.facts.espflash_chip == espflash)
            .map_or(espflash, |profile| profile.facts.id);
        device::remember_chip(&oer_host_os_files::Host, &self.mac, &chip)?;
        Ok(chip)
    }

    /// The board's port now, also a moment behind a reset that took its USB away.
    fn port(&self) -> Result<PathBuf> {
        discovery::wait_for(&self.mac, REATTACH)?.ok_or_else(|| {
            format!(
                "board {} is not on USB: plug it in; if its image switches its USB off, hold BOOT, press RESET \
                 and let BOOT go",
                self.mac
            )
            .into()
        })
    }

    /// Its port, opened by `open`.
    fn opened(
        &self,
        open: impl Fn(&Path) -> std::io::Result<Port>,
    ) -> std::result::Result<Port, String> {
        let port = self.port().map_err(|error| error.to_string())?;
        retrying(PORT_ACCESS, || open(&port)).map_err(|error| taken::why(&port, &error))
    }

    pub(crate) fn write(&self, image: &str, bundle: &ImageBundle) -> Result<Receipt> {
        let store = Store::open(Arc::new(oer_host_os_files::Host))?;
        let profile = Profile::load(&oer_host_os_files::Host, &self.root, &bundle.chip)?;
        // Who has the port is said before anything of the board changes.
        drop(self.opened(reset::open_without_reset)?);
        let port = self.port()?;
        let written = image::write(
            &store,
            &self.mac,
            bundle,
            image,
            Transport {
                port: &port,
                espflash_chip: &profile.facts.espflash_chip,
                hold: false,
            },
            &self.command,
        )?;
        match written.pending_start() {
            // By the writer's own reset.
            Start::Reset => {}
            Start::PowerOn => drop(self.opened(reset::reset_into_application)?),
        }
        written.started()
    }

    pub(crate) fn console(&self, resets: bool) -> std::result::Result<Console, String> {
        let mut port = self.opened(reset::open_without_reset)?;
        if resets {
            reset::reset_usb_serial_jtag(&mut port).map_err(|error| error.to_string())?;
        }
        Ok(of_port(port))
    }

    /// Reset it into its image: the line that its ROM said, if it said one.
    pub(crate) fn reset(&self) -> Result<Option<String>> {
        let said = |port| {
            let console = console::read_for(port, BANNER);
            oer_board_identity::rom::reset_line(&console)
        };
        match said(self.opened(reset::reset_into_application)?) {
            Some(line) => Ok(Some(line)),
            // Its USB went and came back meanwhile.
            None => Ok(said(self.opened(reset::open_without_reset)?)),
        }
    }

    /// Write `bundle` unless the board's receipt says that it runs it: whether it was written.
    pub(crate) fn carry(&self, image: &str, bundle: &ImageBundle) -> Result<bool> {
        let store = Store::open(Arc::new(oer_host_os_files::Host))?;
        if image::carries(&store, &self.mac, bundle)?.is_some() {
            return Ok(false);
        }
        self.write(image, bundle).map(|_| true)
    }

    /// Look at it by its JTAG, without a reset: the record of [`examine::BoardExamination`].
    pub(crate) fn examine(&self) -> Result<serde_json::Value> {
        let chip = self.chip.as_deref().ok_or("its chip is not known")?;
        let words = examine::Words::of_chip(&self.root, chip)?;
        Ok(examine::examine(self.parent, chip, &self.mac, &words)?.record())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_board_device::hold::Memory;

    /// The service holds what it lends, by the lease's name; who goes past it is refused by that name, and has
    /// the board once it came back.
    #[test]
    fn a_board_on_lease_is_refused_by_the_lease_s_name_and_one_that_came_back_is_not() {
        let holds = Memory::default();
        let mac = DeviceId::parse("02:00:00:00:00:0a").unwrap();
        let lent = holds
            .hold(&mac, "lease #7 of ann: cargo hil run aes")
            .unwrap();
        let asks = || held(&holds, "mine", &mac, "cargo fw monitor");
        let by = |refused: Option<NotHad>| match refused {
            Some(NotHad::Used(by)) => by,
            _ => panic!("it is used"),
        };
        assert_eq!(by(asks().err()), "lease #7 of ann: cargo hil run aes");
        lent.release().unwrap();
        let ours = asks().unwrap();
        // And the second command of the same person.
        assert!(by(asks().err()).contains("`cargo fw monitor` (process "));
        drop(ours);
        assert!(asks().is_ok());
    }

    /// Nothing waits on this way: the first that may be held is taken, and where none is, all of them are named.
    #[test]
    fn the_first_that_may_be_held_is_taken_and_where_none_is_each_holder_is_named() {
        let board = |last: u8| Listed {
            id: Some(format!("board-{last}")),
            mac: DeviceId::parse(&format!("02:00:00:00:00:{last:02x}")).unwrap(),
            chip: None,
            port: None,
            now: Now::Free,
        };
        let boards = [board(1), board(2), board(3)];
        let taken = first(&boards, |board| match board.name() {
            "board-1" => Err(NotHad::Used("ann".to_owned())),
            "board-2" => Err(NotHad::Other("another chip".to_owned())),
            _ => Ok(()),
        });
        assert_eq!(taken.unwrap().0.name(), "board-3");
        let none = first::<()>(&boards, |_| Err(NotHad::Used("ann".to_owned())));
        let told = none.unwrap_err().to_string();
        assert!(told.contains("board-1 is used by ann") && told.contains("board-3 is used by ann"));
        let other = first::<()>(&boards, |_| Err(NotHad::Other("another chip".to_owned())));
        assert_eq!(other.unwrap_err().to_string(), "another chip");
    }
}
