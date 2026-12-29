//! Which board a command means.

use std::fmt::Write as _;

use oer_board_identity::DeviceId;
use oer_lab_model::ANY;

/// An attached board, as a command names it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Listed {
    /// Its name in the stand file, where there is one that has it.
    pub id: Option<String>,
    pub mac: DeviceId,
    /// Its chip; none that nobody asked its ROM yet.
    pub chip: Option<String>,
    /// Its port; none while the kernel has not bound it.
    pub port: Option<String>,
    /// What it does now, as far as the way knows without asking.
    pub now: Now,
}

impl Listed {
    /// Its name for a person: the stand file's, or its MAC.
    pub fn name(&self) -> &str {
        self.id.as_deref().unwrap_or_else(|| self.mac.as_str())
    }
}

/// What a board does now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Now {
    /// Nobody uses it.
    Free,
    /// By whom it is used and for which command. A command that names it waits for its turn.
    Used(String),
    /// Why nobody is given it, and so nobody waits for it.
    OutOfService(String),
}

/// What a command does with a board.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Uses {
    /// It reads its console, and resets nothing: a board of any chip.
    Watches,
    /// It writes or resets it: one of these chips.
    Changes(&'static [&'static str]),
}

impl Uses {
    /// A chip that is not known yet is asked once the board is held.
    pub(crate) fn takes(self, chip: Option<&str>) -> bool {
        match (self, chip) {
            (Self::Watches, _) | (Self::Changes(_), None) => true,
            (Self::Changes(chips), Some(chip)) => chips.contains(&chip),
        }
    }

    /// Why it does not take the board `name`, of `chip`.
    pub(crate) fn refuses(self, name: &str, chip: &str) -> String {
        format!(
            "board {name} has the chip {chip}, and this command works with {} only",
            self.what()
        )
    }

    /// The boards that it takes, for a person.
    fn what(self) -> String {
        match self {
            Self::Watches => "any board".to_owned(),
            Self::Changes(chips) => chips.join(" or "),
        }
    }
}

/// The boards as a table: a chip that nobody asked is `unknown`, for a list resets no board.
pub fn table(boards: &[Listed]) -> String {
    let id = |board: &Listed| board.id.clone().unwrap_or_else(|| "-".to_owned());
    let chip = |board: &Listed| board.chip.clone().unwrap_or_else(|| "unknown".to_owned());
    let widest = |of: &dyn Fn(&Listed) -> String, least: &str| {
        let widths = boards.iter().map(|board| of(board).len());
        widths.max().unwrap_or(0).max(least.len())
    };
    let (ids, chips) = (widest(&id, "BOARD"), widest(&chip, "CHIP"));
    let mut table = format!("{:<ids$}  {:<17}  {:<chips$}  PORT", "BOARD", "MAC", "CHIP");
    for board in boards {
        let port = board.port.as_deref().unwrap_or("-");
        // To a string: it does not fail.
        let _ok = write!(
            table,
            "\n{:<ids$}  {:<17}  {:<chips$}  {port}",
            id(board),
            board.mac.as_str(),
            chip(board)
        );
    }
    table
}

/// The board of `boards` that `named` names, by its name, its MAC or its port, for `uses`; without a name the one
/// that is free and that `uses` takes. `command` is the command as it was typed: a refusal ends with the line that
/// goes on from it, wherever there is one.
///
/// # Errors
/// There is none, or there are several, which are listed; or `uses` does not take the one that is named.
pub fn select(
    boards: &[Listed],
    named: Option<&str>,
    uses: Uses,
    command: &str,
) -> Result<Listed, String> {
    is_any_plugged_in(boards, uses)?;
    if let Some(name) = named {
        let mac = DeviceId::parse(name).ok();
        let found = boards.iter().find(|board| {
            board.id.as_deref() == Some(name)
                || mac.as_ref() == Some(&board.mac)
                || board.port.as_deref() == Some(name)
        });
        let Some(board) = found else {
            return Err(format!(
                "no board {name} is plugged in; `--board` takes one of these, by its MAC or its port:\n{}",
                table(boards)
            ));
        };
        return match board.chip.as_deref() {
            Some(chip) if !uses.takes(Some(chip)) => Err(uses.refuses(name, chip)),
            Some(_) | None => Ok(board.clone()),
        };
    }
    let fits = fitting(boards, uses)?;
    let free = fits
        .iter()
        .filter(|board| board.now == Now::Free)
        .cloned()
        .collect::<Vec<_>>();
    match free.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(none_is_free(&fits, command)),
        [first, ..] => Err(format!(
            "several boards are plugged in; choose one with `--board`:\n{}\nfor example:\n  \
             {command} --board {}\nor, for whichever is free first:\n  {command} --board {ANY}",
            table(&free),
            first.name()
        )),
    }
}

/// The boards that `uses` takes, of which the first that comes free is meant: the free ones first, and those whose
/// chip is known before one that has to be asked.
///
/// # Errors
/// There is none, or nobody is given one.
pub fn any(boards: &[Listed], uses: Uses, command: &str) -> Result<Vec<Listed>, String> {
    is_any_plugged_in(boards, uses)?;
    let mut fits = fitting(boards, uses)?;
    if fits
        .iter()
        .all(|board| matches!(board.now, Now::OutOfService(_)))
    {
        return Err(none_is_free(&fits, command));
    }
    fits.sort_by_key(|board| (board.now != Now::Free, board.chip.is_none()));
    Ok(fits)
}

fn is_any_plugged_in(boards: &[Listed], uses: Uses) -> Result<(), String> {
    match boards.is_empty() {
        true => Err(format!(
            "no board is plugged in; connect {} by USB",
            uses.what()
        )),
        false => Ok(()),
    }
}

/// Those of `boards` that `uses` takes; there is one.
fn fitting(boards: &[Listed], uses: Uses) -> Result<Vec<Listed>, String> {
    let fits = boards
        .iter()
        .filter(|board| uses.takes(board.chip.as_deref()));
    let fits = fits.cloned().collect::<Vec<_>>();
    match fits.is_empty() {
        true => Err(format!(
            "this command works with {} only, and none is plugged in; these are:\n{}",
            uses.what(),
            table(boards)
        )),
        false => Ok(fits),
    }
}

/// That every one of `boards` is held, by whom and for what.
pub(crate) fn who_holds(boards: &[Listed]) -> String {
    let mut told = "no board is free:".to_owned();
    for board in boards {
        let now = match &board.now {
            Now::Free => continue,
            Now::Used(by) => format!("used by {by}"),
            Now::OutOfService(why) => format!("out of service: {why}"),
        };
        // To a string: it does not fail.
        let _ok = write!(told, "\n  {} is {now}", board.name());
    }
    told
}

/// The same, with the line that waits for one.
fn none_is_free(boards: &[Listed], command: &str) -> String {
    let mut told = who_holds(boards);
    let waited = boards
        .iter()
        .find(|board| matches!(board.now, Now::Used(_)));
    let _ok = match waited {
        Some(board) => write!(
            told,
            "\nto wait for the first that comes free and then run, type:\n  {command} --board {ANY}\n\
             or, for {name}:\n  {command} --board {name}",
            name = board.name()
        ),
        None => write!(
            told,
            "\nto wait until one is back in service, type:\n  cargo stand wait --service"
        ),
    };
    told
}

#[cfg(test)]
mod tests {
    use super::*;

    const WRITES: Uses = Uses::Changes(&["esp32s31"]);
    const TYPED: &str = "cargo fw run log";

    fn select(boards: &[Listed], named: Option<&str>, uses: Uses) -> Result<Listed, String> {
        super::select(boards, named, uses, TYPED)
    }

    fn board(last: u8, chip: Option<&str>) -> Listed {
        Listed {
            id: None,
            mac: DeviceId::parse(&format!("02:00:00:00:00:{last:02x}")).unwrap(),
            chip: chip.map(str::to_owned),
            port: Some(format!("/dev/ttyACM{last}")),
            now: Now::Free,
        }
    }

    #[test]
    fn the_one_board_that_fits_needs_no_name() {
        assert!(
            select(&[], None, WRITES)
                .unwrap_err()
                .contains("no board is plugged in")
        );
        let ours = board(1, Some("esp32s31"));
        let other = board(2, Some("esp32c5"));
        let unasked = board(3, None);
        let boards = [other.clone(), ours.clone()];
        assert_eq!(select(&boards, None, WRITES), Ok(ours.clone()));
        assert_eq!(
            select(std::slice::from_ref(&unasked), None, WRITES),
            Ok(unasked.clone())
        );
        // Any chip may be watched: there are two now.
        let several = select(&boards, None, Uses::Watches).unwrap_err();
        assert!(several.contains("/dev/ttyACM2"));
        assert!(several.contains("\n  cargo fw run log --board 02:00:00:00:00:02\n"));
        assert!(several.ends_with("\n  cargo fw run log --board any"));
        assert!(select(&[ours, unasked], None, WRITES).is_err());
        assert!(
            select(&[other], None, WRITES)
                .unwrap_err()
                .contains("esp32s31 only, and none is plugged in")
        );
    }

    #[test]
    fn a_board_that_is_used_is_not_taken_without_its_name() {
        let used = Listed {
            now: Now::Used("ann, `hil aes`".to_owned()),
            ..board(1, Some("esp32s31"))
        };
        let free = board(2, Some("esp32s31"));
        let boards = [used.clone(), free.clone()];
        assert_eq!(select(&boards, None, WRITES), Ok(free));
        // Whoever names it waits for it, or is told by whom it is held.
        assert_eq!(select(&boards, Some("/dev/ttyACM1"), WRITES), Ok(used));
    }

    /// Who reads it knows nothing of the project: it says who has the boards and for what, and ends with a line that
    /// may be typed as it stands.
    #[test]
    fn where_no_board_is_free_the_refusal_names_who_has_them_and_the_line_that_waits() {
        let broken = Listed {
            id: Some("one".to_owned()),
            now: Now::OutOfService("its USB is lost".to_owned()),
            ..board(1, Some("esp32s31"))
        };
        let used = Listed {
            id: Some("two".to_owned()),
            now: Now::Used("ann, `hil aes`, 5s of about 1m".to_owned()),
            ..board(2, Some("esp32s31"))
        };
        // Of no use to this command: it is not spoken of.
        let other = board(3, Some("esp32c5"));
        assert_eq!(
            select(&[broken.clone(), used, other.clone()], None, WRITES).unwrap_err(),
            "no board is free:\n  \
             one is out of service: its USB is lost\n  \
             two is used by ann, `hil aes`, 5s of about 1m\n\
             to wait for the first that comes free and then run, type:\n  \
             cargo fw run log --board any\n\
             or, for two:\n  \
             cargo fw run log --board two"
        );
        // Nobody waits for one that nobody is given.
        assert!(
            select(&[broken, other], None, WRITES)
                .unwrap_err()
                .ends_with("\n  cargo stand wait --service")
        );
    }

    #[test]
    fn any_is_each_board_that_fits_the_free_ones_first() {
        let used = Listed {
            now: Now::Used("ann, `hil aes`".to_owned()),
            ..board(1, Some("esp32s31"))
        };
        let unasked = board(2, None);
        let free = board(3, Some("esp32s31"));
        let other = board(4, Some("esp32c5"));
        let boards = [used.clone(), unasked.clone(), free.clone(), other.clone()];
        assert_eq!(
            any(&boards, WRITES, TYPED),
            Ok(vec![free, unasked, used.clone()])
        );
        // All are used: it waits. None is given to anybody, or none fits: it is said before a build.
        assert_eq!(
            any(std::slice::from_ref(&used), WRITES, TYPED),
            Ok(vec![used.clone()])
        );
        let broken = Listed {
            now: Now::OutOfService("its USB is lost".to_owned()),
            ..used
        };
        assert!(
            any(&[broken], WRITES, TYPED)
                .unwrap_err()
                .contains("its USB is lost")
        );
        assert!(
            any(&[other], WRITES, TYPED)
                .unwrap_err()
                .contains("esp32s31 only")
        );
    }

    #[test]
    fn a_name_is_the_stand_s_a_mac_or_a_port() {
        let ours = Listed {
            id: Some("mine".to_owned()),
            ..board(0x0a, Some("esp32s31"))
        };
        let other = board(2, Some("esp32c5"));
        let boards = [ours.clone(), other.clone()];
        for name in [
            "mine",
            "02:00:00:00:00:0a",
            "02:00:00:00:00:0A",
            "/dev/ttyACM10",
        ] {
            assert_eq!(
                select(&boards, Some(name), WRITES),
                Ok(ours.clone()),
                "{name}"
            );
        }
        assert!(select(&boards, Some("theirs"), WRITES).is_err());
        let refused = select(&boards, Some("/dev/ttyACM2"), WRITES).unwrap_err();
        assert!(refused.contains("esp32c5") && refused.contains("esp32s31"));
        assert_eq!(
            select(&boards, Some("/dev/ttyACM2"), Uses::Watches),
            Ok(other)
        );
    }

    #[test]
    fn a_list_says_what_is_not_known() {
        let named = Listed {
            id: Some("mine".to_owned()),
            ..board(1, Some("esp32s31"))
        };
        let lost = Listed {
            port: None,
            ..board(2, None)
        };
        assert_eq!(
            table(&[named, lost]),
            "BOARD  MAC                CHIP      PORT\n\
             mine   02:00:00:00:00:01  esp32s31  /dev/ttyACM1\n\
             -      02:00:00:00:00:02  unknown   -"
        );
    }
}
