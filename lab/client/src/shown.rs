//! How a command shows a person that it waits for a lease. In a terminal one line lives, drawn again each second;
//! without one there is a line for each change, so that a log stays short.

use std::{
    io::Write as _,
    time::{Duration, Instant},
};

use oer_lab_records::waiting::Waiting;

use crate::client::Waited;

/// How often the living line is drawn again.
const DRAWN: Duration = Duration::from_secs(1);

/// The wait of one command, on its standard error.
pub struct Shown {
    /// What the command's lines begin with.
    name: &'static str,
    began: Instant,
    /// What was told last, and when.
    told: Option<(Waiting, Instant)>,
    /// The living line; none where the standard error is no terminal.
    live: Option<Live>,
}

/// The line that is drawn over itself.
struct Live {
    turn: usize,
    drawn: Option<Instant>,
}

impl Shown {
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            began: Instant::now(),
            told: None,
            live: oer_host_os_process::terminal::columns().map(|_| Live {
                turn: 0,
                drawn: None,
            }),
        }
    }

    /// Show what the wait came to.
    pub fn hears(&mut self, waited: Waited<'_>) {
        let now = Instant::now();
        if let Waited::For(waiting) = waited {
            self.told = Some((waiting.clone(), now));
        }
        let Some((waiting, told)) = &self.told else {
            return;
        };
        let Some(live) = &mut self.live else {
            if let Waited::For(_) = waited {
                let waited = now.saturating_duration_since(self.began);
                eprintln!("{}: {}", self.name, waiting.told(waited, Duration::ZERO));
            }
            return;
        };
        let is_due = live
            .drawn
            .is_none_or(|drawn| now.saturating_duration_since(drawn) >= DRAWN);
        if !is_due && matches!(waited, Waited::Still) {
            return;
        }
        let line = line(
            (self.name, live.turn),
            &waiting.told(
                now.saturating_duration_since(self.began),
                now.saturating_duration_since(*told),
            ),
            oer_host_os_process::terminal::columns().unwrap_or(LEAST),
        );
        live.turn = live.turn.wrapping_add(1);
        live.drawn = Some(now);
        // A terminal that is gone ends the command by its signal.
        let _gone = write!(std::io::stderr(), "\r\x1b[2K{line}");
    }
}

impl Drop for Shown {
    /// The next line stands where the living one was.
    fn drop(&mut self) {
        if self.live.as_ref().is_some_and(|live| live.drawn.is_some()) {
            let _gone = write!(std::io::stderr(), "\r\x1b[2K");
        }
    }
}

/// The columns of a terminal that does not say how many it has.
const LEAST: usize = 80;

/// The living line of the command `name` at its `turn`, in `columns`: one that is broken into two would not be drawn
/// over.
fn line((name, turn): (&str, usize), told: &str, columns: usize) -> String {
    let wheel = ["|", "/", "-", "\\"].into_iter().cycle().nth(turn % 4);
    let whole = format!("{name}: {} {told}", wheel.unwrap_or("|"));
    let room = if columns == 0 { LEAST } else { columns }.saturating_sub(1);
    match whole.char_indices().nth(room) {
        None => whole,
        Some(_) => {
            let kept = whole.chars().take(room.saturating_sub(1));
            kept.chain(['…']).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_lab_records::waiting::{Lasts, Wait};

    #[test]
    fn the_living_line_counts_on_from_what_was_told_and_stays_one_line() {
        let waiting = Waiting {
            waits: vec![Wait {
                what: "ann uses mine for `hil aes`".to_owned(),
                lasts: Some(Lasts {
                    so_far: Duration::from_secs(5),
                    usual: Duration::from_secs(60),
                }),
            }],
            ahead: 1,
        };
        let told = waiting.told(Duration::from_secs(72), Duration::from_secs(10));
        let at = |turn, columns| line(("fw", turn), &told, columns);
        assert_eq!(
            at(1, 200),
            "fw: / waiting 1m12s, 1 before you: ann uses mine for `hil aes`, 15s of about 1m"
        );
        assert_ne!(at(1, 200), at(2, 200));
        assert_eq!(at(1, 20).chars().count(), 19);
        assert!(at(1, 20).ends_with('…'));
        // A terminal that says nothing of its width.
        assert_eq!(at(1, 0), at(1, LEAST));
    }
}
