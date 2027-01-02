//! The rules of the controller's and of the arbiter's models, held at the lanes: each command that a turn
//! gives and each end that it reads is seen here, whichever level is at the other end and whatever comes
//! between two reads. The rules are of what may be asked when, so none of them knows a state of the
//! controller's.
//!
//! - `C1`: a run is asked of a stopped radio, and with no command of a role's out;
//! - `C2`: a halt is asked of a running one, with none out and no link standing;
//! - `C3`: a release is asked of a stopped one, with none out;
//! - `C4`: nothing is asked behind a release;
//! - `C5`: at rest every command ended, and the radio is as the controller heard;
//! - `C6`: a turn gives a lane as many commands at the most as it has tickets, which bounds it;
//! - `M1`: one move is out at a time, and only of a running radio;
//! - `M2`: a linked station leaves with a move once its access point heard that it does;
//! - `M3`: it says that it is back behind every end of such a move, one that did not begin among them, and
//!   behind an `Away` that nobody heard; not before the end.

use oer_protocols_ieee80211_core_datapath::engine::{FrameEnd, StationIs};
use oer_protocols_ieee80211_core_installation::keeper::{
    NotMoved, RADIO_TICKETS, RadioAnswer, RadioCommand, RadioEnded,
};
use oer_protocols_ieee80211_core_installation::mover::Move;

/// What of a role's command the rules look at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Asks {
    /// The station's link is made, or ends with this.
    Links,
    Unlinks,
    Is(StationIs),
    /// What the engine keeps until there is something to say.
    /// It waits for the air to rest.
    Idles,
    Watches,
    /// The same of a client of our network.
    WatchesAClient,
    /// A frame, which waits for a client that sleeps.
    ToAClient,
    Another,
}

/// What of the end of one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EndOf {
    Is(FrameEnd),
    Watched,
    Idle,
    WatchedAClient,
    ToAClient,
    Another,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Radio {
    Off,
    Starts,
    Runs,
    /// A move is out, the station's alone or another.
    Moves(Whose),
    Halts,
    Releases,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Whose {
    Station,
    /// It stays on its channel with RF closed.
    Sleeps,
    All,
}

/// How the clients of a network of ours are in a meeting.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Clients {
    Listen,
    Sleep,
}

/// Where the access point believes the station to be.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Sleep {
    Awake,
    /// The word is out.
    Says(StationIs),
    /// It was told, and heard so.
    Told(FrameEnd),
    /// What it left for is over: it is to say that it is back.
    Owes,
}

/// What the lanes showed so far.
#[derive(Debug)]
pub struct Rules {
    radio: Radio,
    /// The commands of the roles that did not end.
    out: usize,
    /// A watch among them did not end: it may wait for as long as its link.
    watches: bool,
    /// The engine waits for the air to rest, for some milliseconds: no rest of a turn ends it.
    idles: bool,
    /// Whether the clients of our network sleep, and the frames of its controller that wait for one.
    clients: Clients,
    kept: usize,
    /// The same of our network's clients.
    of_clients: usize,
    links: bool,
    sleep: Sleep,
    /// The commands of this turn: the radio's and the roles'.
    given: (usize, usize),
    /// The tickets of the roles' lanes.
    tickets: usize,
    pub seen: Seen,
}

/// How often what the rules are about was seen, so that a test may ask for it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Seen {
    pub runs: usize,
    pub halts: usize,
    /// The moves of a station that has a link.
    pub leaves: usize,
    /// The sleeps that were ordered.
    pub slept: usize,
    /// Those of them that ended without the radio having been there.
    pub stayed: usize,
    /// The runs that ended with a move.
    pub lost: usize,
}

impl Rules {
    pub fn new(tickets: usize, clients: Clients) -> Self {
        Self {
            given: (0, 0),
            tickets,
            radio: Radio::Off,
            out: 0,
            watches: false,
            idles: false,
            clients,
            kept: 0,
            of_clients: 0,
            links: false,
            sleep: Sleep::Awake,
            seen: Seen::default(),
        }
    }

    /// A turn begins.
    pub fn turns(&mut self) {
        self.given = (0, 0);
    }

    pub fn asks_radio<T, C>(&mut self, command: &RadioCommand<T, C>) {
        self.given.0 += 1;
        assert!(self.given.0 <= RADIO_TICKETS, "C6 {self:?}");
        assert_ne!(
            self.radio,
            Radio::Releases,
            "C4 nothing is asked behind a release"
        );
        let whole = self.out == 0;
        self.radio = match command {
            RadioCommand::Run { .. } => {
                assert_eq!(
                    self.radio,
                    Radio::Off,
                    "C1 a run of a radio that is not stopped"
                );
                assert!(whole, "C1 a run with a command of a role's out");
                self.seen.runs += 1;
                Radio::Starts
            }
            RadioCommand::Halt(_) => {
                assert_eq!(
                    self.radio,
                    Radio::Runs,
                    "C2 a halt of a radio that does not run"
                );
                assert!(whole, "C2 a halt with a command of a role's out");
                assert!(!self.links, "C2 a halt under a link");
                self.seen.halts += 1;
                Radio::Halts
            }
            RadioCommand::Release(..) => {
                assert_eq!(
                    self.radio,
                    Radio::Off,
                    "C3 a release of a radio that is not stopped"
                );
                assert!(whole, "C3 a release with a command of a role's out");
                Radio::Releases
            }
            RadioCommand::Move(_, to) => {
                assert_eq!(
                    self.radio,
                    Radio::Runs,
                    "M1 a move beside another, or without a run"
                );
                if let Move::Sleep { .. } = to {
                    let heard = Sleep::Told(FrameEnd::Delivered);
                    assert_eq!(self.sleep, heard, "M4 nobody heard that the radio sleeps");
                    self.seen.slept += 1;
                    Radio::Moves(Whose::Sleeps)
                } else if let Move::Station { .. } = to {
                    if self.links {
                        let heard = Sleep::Told(FrameEnd::Delivered);
                        assert_eq!(self.sleep, heard, "M2 nobody heard that the station leaves");
                        self.seen.leaves += 1;
                    }
                    Radio::Moves(Whose::Station)
                } else {
                    Radio::Moves(Whose::All)
                }
            }
        };
    }

    pub fn radio_ended<T>(&mut self, ended: &RadioEnded<T>) {
        let ended = match ended {
            // What was asked of the run ends behind this. A start says so itself.
            RadioEnded::RunOver(_) => {
                if let Radio::Runs = self.radio {
                    self.radio = Radio::Off;
                }
                self.run_over();
                return;
            }
            RadioEnded::Answer(_, answer) => answer,
        };
        let was = self.radio;
        self.radio = match ended {
            RadioAnswer::Started => Radio::Runs,
            RadioAnswer::Moved { .. }
            | RadioAnswer::Slept { .. }
            | RadioAnswer::NotMoved(NotMoved::Stays(_)) => Radio::Runs,
            RadioAnswer::NotStarted(_) | RadioAnswer::NotMoved(_) | RadioAnswer::Halted => {
                Radio::Off
            }
            RadioAnswer::Released => Radio::Releases,
        };
        if let Radio::Moves(whose) = was {
            if self.radio == Radio::Off {
                self.seen.lost += 1;
                return;
            }
            if whose == Whose::Station && self.links {
                self.sleep = Sleep::Owes;
                if let RadioAnswer::NotMoved(_) = ended {
                    self.seen.stayed += 1;
                }
            }
        }
    }

    /// Nothing of the run is left, on either side of the air.
    fn run_over(&mut self) {
        (self.links, self.sleep) = (false, Sleep::Awake);
    }

    pub fn orders(&mut self, asks: Asks) {
        assert_ne!(
            self.radio,
            Radio::Releases,
            "C4 nothing is asked behind a release"
        );
        self.out += 1;
        self.given.1 += 1;
        assert!(self.given.1 <= self.tickets, "C6 {self:?}");
        match asks {
            Asks::Links => self.links = true,
            Asks::Unlinks => self.run_over(),
            Asks::Is(is) => {
                if is == StationIs::Home {
                    let away = Radio::Moves(Whose::Station);
                    assert_ne!(self.radio, away, "M3 it is back before the move's end");
                }
                self.sleep = Sleep::Says(is);
            }
            Asks::Watches => self.watches = true,
            Asks::Idles => self.idles = true,
            Asks::WatchesAClient => self.of_clients += 1,
            Asks::ToAClient => self.kept += 1,
            Asks::Another => {}
        }
    }

    pub fn role_ended(&mut self, came: EndOf) {
        self.out = self.out.checked_sub(1).expect("each end is of a command");
        match came {
            EndOf::Is(end) => {
                self.sleep = match self.sleep {
                    Sleep::Says(StationIs::Away) => Sleep::Told(end),
                    Sleep::Says(StationIs::Home) => Sleep::Awake,
                    // The link went, and the word with it.
                    other => other,
                };
            }
            EndOf::Watched => self.watches = false,
            EndOf::Idle => self.idles = false,
            EndOf::WatchedAClient => self.of_clients -= 1,
            EndOf::ToAClient => self.kept -= 1,
            EndOf::Another => {}
        }
    }

    /// Nothing moves until a deadline: `runs` is whether the level's radio does.
    pub fn rest(&self, runs: bool) {
        let on = matches!(self.radio, Radio::Runs | Radio::Moves(_));
        assert_eq!(on, runs, "C5 they differ of the radio: {self:?}");
        let watches = usize::from(self.watches && self.links)
            + usize::from(self.idles && self.links)
            + self.of_clients;
        let kept = match self.clients {
            Clients::Listen => 0,
            Clients::Sleep => self.kept,
        };
        let waits = watches..=watches + kept;
        assert!(
            waits.contains(&self.out),
            "C5 a command did not end: {self:?}"
        );
        if self.radio == Radio::Runs {
            assert!(
                matches!(self.sleep, Sleep::Awake | Sleep::Told(FrameEnd::Delivered)),
                "M3 the station does not say that it is back: {self:?}"
            );
        }
    }

    /// The script is over: nothing is left of an absence.
    pub fn ends(&self) {
        if self.radio == Radio::Runs {
            assert_eq!(self.sleep, Sleep::Awake, "M3 the station sleeps for good");
        }
    }
}
