//! Which board a command means.

use std::fmt::Write as _;

use oer_board_identity::DeviceId;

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
    /// Whether nobody uses it, as far as the way knows without asking.
    pub free: bool,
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

    /// Why it does not take a board of `chip`.
    pub(crate) fn refuses(self, chip: &str) -> String {
        match self {
            Self::Watches => "it is only watched".to_owned(),
            Self::Changes(chips) => {
                format!(
                    "it is an {chip}, and this tool resets and writes {} alone",
                    chips.join(", ")
                )
            }
        }
    }
}

/// The boards as a table: a chip that nobody asked is `?`, for a list resets no board.
pub fn table(boards: &[Listed]) -> String {
    let id = |board: &Listed| board.id.clone().unwrap_or_else(|| "-".to_owned());
    let chip = |board: &Listed| board.chip.clone().unwrap_or_else(|| "?".to_owned());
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
/// that is free and that `uses` takes.
///
/// # Errors
/// There is none, or there are several, which are listed; or `uses` does not take the one that is named.
pub fn select(boards: &[Listed], named: Option<&str>, uses: Uses) -> Result<Listed, String> {
    if let Some(name) = named {
        let mac = DeviceId::parse(name).ok();
        let found = boards.iter().find(|board| {
            board.id.as_deref() == Some(name)
                || mac.as_ref() == Some(&board.mac)
                || board.port.as_deref() == Some(name)
        });
        let Some(board) = found else {
            return Err(format!(
                "no attached board is `{name}`; {}",
                attached(boards)
            ));
        };
        return match board.chip.as_deref() {
            Some(chip) if !uses.takes(Some(chip)) => {
                Err(format!("board `{name}`: {}", uses.refuses(chip)))
            }
            Some(_) | None => Ok(board.clone()),
        };
    }
    let fits = |board: &&Listed| uses.takes(board.chip.as_deref());
    let mut free = boards.iter().filter(fits).filter(|board| board.free);
    match (free.next(), free.next()) {
        (Some(one), None) => Ok(one.clone()),
        (Some(_), Some(_)) => Err(format!(
            "several boards are attached; name one with --board:\n{}",
            table(boards)
        )),
        (None, _) if boards.iter().any(|board| fits(&board)) => Err(format!(
            "every board that this command takes is used; {}",
            attached(boards)
        )),
        (None, _) => Err(format!(
            "no board that this command takes is attached; {}",
            attached(boards)
        )),
    }
}

fn attached(boards: &[Listed]) -> String {
    if boards.is_empty() {
        return "no board is attached to USB".to_owned();
    }
    format!("attached:\n{}", table(boards))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WRITES: Uses = Uses::Changes(&["esp32s31"]);

    fn board(last: u8, chip: Option<&str>) -> Listed {
        Listed {
            id: None,
            mac: DeviceId::parse(&format!("02:00:00:00:00:{last:02x}")).unwrap(),
            chip: chip.map(str::to_owned),
            port: Some(format!("/dev/ttyACM{last}")),
            free: true,
        }
    }

    #[test]
    fn the_one_board_that_fits_needs_no_name() {
        assert!(
            select(&[], None, WRITES)
                .unwrap_err()
                .contains("no board is attached")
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
        assert!(several.contains("--board") && several.contains("/dev/ttyACM2"));
        assert!(select(&[ours, unasked], None, WRITES).is_err());
        assert!(
            select(&[other], None, WRITES)
                .unwrap_err()
                .contains("takes is attached")
        );
    }

    #[test]
    fn a_board_that_is_used_is_not_taken_without_its_name() {
        let used = Listed {
            free: false,
            ..board(1, Some("esp32s31"))
        };
        let free = board(2, Some("esp32s31"));
        let boards = [used.clone(), free.clone()];
        assert_eq!(select(&boards, None, WRITES), Ok(free));
        let alone = std::slice::from_ref(&used);
        assert!(select(alone, None, WRITES).unwrap_err().contains("is used"));
        // Whoever names it waits for it, or is told by whom it is held.
        assert_eq!(select(&boards, Some("/dev/ttyACM1"), WRITES), Ok(used));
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
             -      02:00:00:00:00:02  ?         -"
        );
    }
}
