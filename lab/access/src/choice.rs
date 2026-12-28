//! Which way a command goes, decided once as it begins. The questions read the host ([`crate::Way::choose`]);
//! the answer is a function of theirs.

/// What the command was told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Asked {
    Nothing,
    /// To go past the laboratory's service.
    Direct,
}

/// Whether the command runs inside a lease of the service, whose token it has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lease {
    Outside,
    Inside,
}

/// Whether this computer has a laboratory: the service's units, which `cargo stand install` writes and nothing
/// else does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Laboratory {
    None,
    Installed,
}

/// What came of a hello to the service.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Answer {
    /// Any answer, also that somebody holds the stand.
    Answers,
    /// Nobody is at its socket.
    Nobody(String),
    /// It took the connection and did not greet.
    Silent(String),
}

/// The way.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Choice {
    /// The board's own port. The laboratory, if there is one, does not see the run.
    Direct(Laboratory),
    Service,
}

/// Why there is no way.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NoWay {
    /// `--direct` inside a lease.
    InsideALease,
    /// The service is there and does not answer.
    Unanswered(String),
}

impl std::fmt::Display for NoWay {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InsideALease => formatter.write_str(
                "`--direct` inside a lease: the service holds the board for this command already, and a write \
                 past it would leave what it knows of the board untrue; drop `--direct`",
            ),
            Self::Unanswered(why) => write!(
                formatter,
                "the laboratory of this computer does not answer: {why}\n  what it does: `systemctl --user \
                 status oer-lab.service`\n  past it, unseen by whoever shares the boards: `--direct`"
            ),
        }
    }
}

impl std::error::Error for NoWay {}

/// The way of a command that was told `asked`. The service is greeted (`hello`) only where its answer decides.
///
/// # Errors
/// There is none.
pub fn choose(
    asked: Asked,
    lease: Lease,
    laboratory: Laboratory,
    hello: impl FnOnce() -> Answer,
) -> Result<Choice, NoWay> {
    match (asked, lease) {
        (Asked::Direct, Lease::Inside) => return Err(NoWay::InsideALease),
        (Asked::Direct, Lease::Outside) => return Ok(Choice::Direct(laboratory)),
        (Asked::Nothing, Lease::Inside) => return Ok(Choice::Service),
        (Asked::Nothing, Lease::Outside) => {}
    }
    match (hello(), laboratory) {
        // One that was started by hand has no unit, and may hold a board.
        (Answer::Answers, _) => Ok(Choice::Service),
        // A socket's file that is left behind says nothing.
        (Answer::Nobody(_), Laboratory::None) => Ok(Choice::Direct(Laboratory::None)),
        (Answer::Nobody(why), Laboratory::Installed) | (Answer::Silent(why), _) => {
            Err(NoWay::Unanswered(why))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unasked() -> Answer {
        panic!("the service's answer decides nothing here")
    }

    #[test]
    fn what_is_told_goes_before_what_is_there() {
        for laboratory in [Laboratory::None, Laboratory::Installed] {
            assert_eq!(
                choose(Asked::Direct, Lease::Outside, laboratory, unasked),
                Ok(Choice::Direct(laboratory))
            );
            assert_eq!(
                choose(Asked::Direct, Lease::Inside, laboratory, unasked),
                Err(NoWay::InsideALease)
            );
            assert_eq!(
                choose(Asked::Nothing, Lease::Inside, laboratory, unasked),
                Ok(Choice::Service)
            );
        }
    }

    #[test]
    fn a_silent_service_is_never_gone_past_unasked() {
        let way =
            |laboratory, answer| choose(Asked::Nothing, Lease::Outside, laboratory, || answer);
        let nobody = || Answer::Nobody("refused".to_owned());
        let silent = || Answer::Silent("nothing for 20 s".to_owned());
        for laboratory in [Laboratory::None, Laboratory::Installed] {
            assert_eq!(way(laboratory, Answer::Answers), Ok(Choice::Service));
            assert_eq!(
                way(laboratory, silent()),
                Err(NoWay::Unanswered("nothing for 20 s".to_owned()))
            );
        }
        assert_eq!(
            way(Laboratory::None, nobody()),
            Ok(Choice::Direct(Laboratory::None))
        );
        let refused = way(Laboratory::Installed, nobody()).unwrap_err();
        assert!(refused.to_string().contains("`--direct`"), "{refused}");
    }
}
