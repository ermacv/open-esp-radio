use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use oer_os_files::{FileSystem as _, Memory};

use super::*;

/// A phone that is played: what is on its screen, what it is joined to and what it has saved.
#[derive(Default)]
struct Played {
    now: Duration,
    /// Not on USB.
    away: bool,
    locked: bool,
    /// How often the list is drawn before our network is in sight.
    below: u32,
    /// The dialog that asks for the passphrase is open.
    asks: bool,
    /// How many of the next taps meet another's row, whose dialog opens.
    strays: u32,
    anothers: bool,
    /// A dialog lies over the list, and what the look finds of it.
    over: Option<&'static str>,
    /// The settings that begin anew do not take it with them, nor does a word to go back.
    stays: bool,
    /// The row comes in sight under the settings' title, where a tap meets the title.
    under_the_title: bool,
    /// The dialog of a tap comes so late that no look of the joining sees it.
    late: bool,
    /// The network refuses the phone, which says so.
    refuses: bool,
    /// Our network was saved before.
    knows: bool,
    typed: Option<String>,
    /// The passphrase that the network takes.
    takes: Option<&'static str>,
    joined: Option<u32>,
    saved: Vec<u32>,
    /// Every script that it ran.
    ran: Vec<String>,
}

const NAME: &str = "oer-phone-1a";
const KEY: &str = "0123456789abcdef";
const NUMBER: u32 = 12;
/// The word of a refusal by a network of the stand's.
const REFUSAL: &str = "refusal [48,900][1032,980]\nours [48,1000][1032,1100]\n";
const LEDGER: &str = "/state/phone.json";

#[derive(Clone, Default)]
struct Fake(Rc<RefCell<Played>>);

impl Shell for Fake {
    fn run(&mut self, script: &str, _: Duration) -> Result<String> {
        let mut played = self.0.borrow_mut();
        if played.away {
            return Err("the phone is not on USB".to_owned());
        }
        played.ran.push(script.to_owned());
        let first = |what: &str| script.starts_with(what);
        Ok(if first("s=$(cmd wifi status") {
            match played.joined {
                Some(_) if script.contains(NAME) => format!(
                    "ours {NAME}\nIP: /10.231.0.17\nSecurity type: 2\nSupplicant state: COMPLETED\n\
                     Frequency: 2472MHz\n"
                ),
                Some(_) | None => "another\n".to_owned(),
            }
        } else if script.contains("uiautomator dump") {
            if played.locked {
                "elsewhere\n".to_owned()
            } else if let Some(over) = played.over {
                format!("settings\njoin [48,1206][1032,1386]\n{over}")
            } else if played.anothers {
                "settings\nkey [40,1000][1000,1100]\njoin [800,1200][1000,1300]\n".to_owned()
            } else if played.asks {
                "settings\nnamed [40,900][1000,960]\nkey [40,1000][1000,1100]\njoin [800,1200][1000,1300]\n"
                    .to_owned()
            } else if played.below == 0 && played.under_the_title {
                "settings\nrow [40,320][1000,380]\nlist [0,300][1080,2300]\n".to_owned()
            } else if played.below == 0 {
                "settings\nrow [40,1000][1000,1100]\nlist [0,300][1080,2300]\n".to_owned()
            } else {
                "settings\nlist [0,300][1080,2300]\n".to_owned()
            }
        } else if first("input swipe") {
            played.below = played.below.saturating_sub(1);
            if script.starts_with("input swipe 540 800 540 1300") {
                played.under_the_title = false;
            }
            String::new()
        } else if first("input tap 520 1050") {
            if played.refuses {
                played.over = Some(REFUSAL);
            } else if played.late {
                // Nobody sees it.
            } else if played.strays > 0 {
                played.strays -= 1;
                played.anothers = true;
            } else if played.knows {
                (played.joined, played.saved) = (Some(NUMBER), vec![NUMBER]);
            } else if !played.asks {
                played.asks = played.takes.is_some();
                if played.takes.is_none() {
                    (played.joined, played.saved) = (Some(NUMBER), vec![NUMBER]);
                }
            } else {
                // The dialog is there already.
            }
            String::new()
        } else if first("input keyevent KEYCODE_BACK") {
            (played.anothers, played.asks) = (false, false);
            if !played.stays {
                played.over = None;
            }
            String::new()
        } else if first("input text ") {
            assert!(!played.anothers, "a passphrase of ours in another's dialog");
            played.typed = script.split(' ').nth(2).map(str::to_owned);
            String::new()
        } else if first("input tap 900 1250") {
            played.asks = false;
            played.saved = vec![NUMBER];
            if played.typed.as_deref() == played.takes {
                played.joined = Some(NUMBER);
            }
            String::new()
        } else if first("s=$(cmd wifi list-networks") && script.contains(NAME) {
            played
                .saved
                .last()
                .map_or(String::new(), |number| format!("{number}\n"))
        } else if first("cmd wifi forget-network 12 ") {
            played.saved.clear();
            played.joined = None;
            String::new()
        } else if script == script::SETTINGS {
            // A dialog belongs to the settings that had it.
            (played.anothers, played.asks) = (false, false);
            if !played.stays {
                played.over = None;
            }
            String::new()
        } else {
            panic!("the phone knows no {script}")
        })
    }

    fn pause(&mut self, wait: Duration) -> Result<()> {
        self.0.borrow_mut().now += wait;
        Ok(())
    }

    fn now(&self) -> Duration {
        self.0.borrow().now
    }
}

struct Bench {
    fs: Memory,
    fake: Fake,
}

impl Bench {
    fn new(played: Played) -> Self {
        let fs = Memory::new();
        fs.create_dir(Path::new("/state")).unwrap();
        Self {
            fs,
            fake: Fake(Rc::new(RefCell::new(played))),
        }
    }

    /// The phone as a service finds it: nothing but the ledger is kept from before.
    fn phone(&self) -> Phone<Fake> {
        Phone::new(self.fake.clone(), self.ledger())
    }

    fn ledger(&self) -> Ledger {
        Ledger::at(Arc::new(self.fs.clone()), LEDGER)
    }

    fn joins(&self) -> Result<PhoneJoined> {
        let key = Passphrase::new(KEY).unwrap();
        self.phone().join(&Name::new(NAME).unwrap(), Some(&key))
    }
}

fn takes_our_key() -> Played {
    Played {
        takes: Some(KEY),
        below: 7,
        ..Played::default()
    }
}

#[test]
fn the_phone_joins_as_a_person_does_and_forgets() {
    let bench = Bench::new(takes_our_key());
    bench.phone().is_ready().unwrap();
    let joined = bench.joins().unwrap();
    assert_eq!(joined.link.address, Some(Ipv4Addr::new(10, 231, 0, 17)));
    assert_eq!(bench.phone().state().unwrap(), PhoneWifi::Ours(joined.link));
    assert_eq!(bench.ledger().read().unwrap().networks, [NAME]);
    bench.phone().forget(&Name::new(NAME).unwrap()).unwrap();
    assert!(bench.fake.0.borrow().saved.is_empty());
    bench.phone().settle().unwrap();
    assert!(bench.ledger().read().unwrap().is_nothing());
}

/// The list moved between the look and the tap. The other one's dialog is closed, nothing is typed into it, and
/// ours is tapped anew.
#[test]
fn a_tap_that_met_another_s_row_types_nothing_there() {
    for strays in 0..4 {
        let bench = Bench::new(Played {
            strays,
            ..takes_our_key()
        });
        assert_eq!(bench.joins().is_ok(), strays < 3, "{strays}");
        assert_eq!(bench.fake.0.borrow().typed.is_some(), strays < 3);
    }
}

#[test]
fn a_network_that_the_phone_knows_asks_for_nothing_and_is_tapped_once() {
    let bench = Bench::new(Played {
        knows: true,
        ..takes_our_key()
    });
    bench.joins().unwrap();
    let played = bench.fake.0.borrow();
    assert_eq!(played.typed, None);
    let taps = played
        .ran
        .iter()
        .filter(|script| script.starts_with("input tap"));
    assert_eq!(taps.count(), 1);
}

#[test]
fn an_open_network_needs_no_passphrase() {
    let bench = Bench::new(Played::default());
    bench.phone().join(&Name::new(NAME).unwrap(), None).unwrap();
    bench.phone().settle().unwrap();
    let played = bench.fake.0.borrow();
    assert!(played.saved.is_empty() && played.typed.is_none());
}

/// A service that ended in the middle: the next one has the ledger alone, and takes back what was done.
#[test]
fn what_a_cut_lease_left_is_taken_back() {
    let bench = Bench::new(takes_our_key());
    bench.joins().unwrap();
    bench.phone().settle().unwrap();
    let played = bench.fake.0.borrow();
    assert!(played.saved.is_empty() && played.joined.is_none());
}

#[test]
fn a_phone_that_has_nothing_of_ours_is_not_asked() {
    let bench = Bench::new(Played {
        away: true,
        ..Played::default()
    });
    bench.phone().settle().unwrap();
    assert!(bench.phone().is_ready().is_err());
    assert!(bench.fake.0.borrow().ran.is_empty());
}

/// It went away while it was joined, and comes back still joined.
#[test]
fn a_phone_that_went_away_with_our_network_is_settled_once_it_is_back() {
    let bench = Bench::new(takes_our_key());
    bench.joins().unwrap();
    bench.fake.0.borrow_mut().away = true;
    let why = bench.phone().settle().unwrap_err();
    assert!(why.contains("not on USB") && why.contains(NAME), "{why}");
    assert_eq!(bench.ledger().read().unwrap().networks, [NAME]);
    bench.fake.0.borrow_mut().away = false;
    bench.phone().settle().unwrap();
    assert!(bench.fake.0.borrow().saved.is_empty());
    assert!(bench.ledger().read().unwrap().is_nothing());
}

/// The passphrase was wrong: the phone saved the network and never joined it.
#[test]
fn a_network_that_was_saved_and_never_joined_is_forgotten_too() {
    let bench = Bench::new(Played {
        takes: Some("another-key"),
        ..Played::default()
    });
    let why = bench.joins().unwrap_err();
    assert!(why.contains("60 s") && !why.contains(KEY), "{why}");
    assert_eq!(bench.fake.0.borrow().saved, [NUMBER]);
    bench.phone().settle().unwrap();
    assert!(bench.fake.0.borrow().saved.is_empty());
}

/// The owner forgot it already: nothing is told to go.
#[test]
fn a_network_that_is_gone_already_is_not_forgotten_again() {
    let bench = Bench::new(takes_our_key());
    bench.joins().unwrap();
    bench.fake.0.borrow_mut().saved.clear();
    bench.phone().settle().unwrap();
    let played = bench.fake.0.borrow();
    assert!(
        !played
            .ran
            .iter()
            .any(|script| script.contains("forget-network"))
    );
}

#[test]
fn a_locked_phone_is_said_to_be_locked_and_nothing_is_tapped() {
    let bench = Bench::new(Played {
        locked: true,
        ..takes_our_key()
    });
    assert!(bench.phone().is_ready().unwrap_err().contains("unlocks"));
    assert!(bench.joins().unwrap_err().contains("unlocks"));
    let played = bench.fake.0.borrow();
    assert!(
        !played
            .ran
            .iter()
            .any(|script| script.starts_with("input tap"))
    );
}

/// The ledger is written before the phone is touched: where it cannot be, the phone is not.
#[test]
fn a_ledger_that_cannot_be_written_leaves_the_phone_untouched() {
    let bench = Bench::new(takes_our_key());
    bench.fs.fail(
        oer_os_files::Operation::Rename,
        oer_os_files::Fault::Refuse(oer_os_files::Errno::ACCESS),
    );
    assert!(bench.joins().unwrap_err().contains(LEDGER));
    assert!(bench.fake.0.borrow().ran.is_empty());
    // And one that cannot be read says nothing of an empty phone.
    let broken = Bench::new(takes_our_key());
    broken
        .fs
        .create_new(Path::new(LEDGER), 0o600)
        .unwrap()
        .write_all(b"{")
        .unwrap();
    assert!(broken.phone().settle().unwrap_err().contains(LEDGER));
}

#[test]
fn a_network_that_never_shows_ends_the_search() {
    let bench = Bench::new(Played {
        below: 1_000,
        ..takes_our_key()
    });
    assert!(bench.joins().unwrap_err().contains("does not show"));
}

/// Whatever was left over the list goes before the work begins, and the phone joins.
#[test]
fn what_was_left_over_the_list_is_closed_before_the_work() {
    for over in [
        "",
        REFUSAL,
        "key [40,1000][1000,1100]\n",
        "ours [48,1000][1032,1100]\n",
    ] {
        let bench = Bench::new(Played {
            over: Some(over),
            ..takes_our_key()
        });
        bench.joins().unwrap();
        assert_eq!(bench.fake.0.borrow().over, None);
    }
}

/// One that does not close is said at the grant, and by a joining before anything of it is done.
#[test]
fn a_window_that_does_not_close_ends_the_work_at_once() {
    let bench = Bench::new(Played {
        over: Some("key [40,1000][1000,1100]\n"),
        stays: true,
        ..takes_our_key()
    });
    let does_not_close = |why: String| assert!(why.contains("does not close"), "{why}");
    does_not_close(bench.phone().is_ready().unwrap_err());
    does_not_close(bench.joins().unwrap_err());
    let played = bench.fake.0.borrow();
    let touched = |script: &String| {
        ["input tap", "input swipe", "input text"]
            .iter()
            .any(|what| script.starts_with(what))
    };
    assert!(!played.ran.iter().any(touched));
    assert!(played.now < Duration::from_secs(60));
}

/// A joining that failed leaves no window: the last thing that it asks is whether the list is in front.
#[test]
fn a_joining_ends_with_the_list_in_front_whatever_came_of_it() {
    for played in [
        takes_our_key(),
        Played {
            late: true,
            ..takes_our_key()
        },
        Played {
            takes: Some("another-key"),
            ..Played::default()
        },
        Played {
            refuses: true,
            ..takes_our_key()
        },
    ] {
        let bench = Bench::new(played);
        let _joined = bench.joins();
        let played = bench.fake.0.borrow();
        assert!(!played.asks && !played.anothers && played.over.is_none());
        let last = played
            .ran
            .iter()
            .rev()
            .take(2)
            .map(String::as_str)
            .collect::<Vec<_>>();
        assert!(last[0].contains("uiautomator dump") && last[1] == script::SETTINGS);
    }
}

/// The title of the settings lies over the top of the list and takes a tap there: the row is drawn down first.
#[test]
fn a_row_under_the_title_is_not_tapped_there() {
    let bench = Bench::new(Played {
        under_the_title: true,
        ..takes_our_key()
    });
    bench.joins().unwrap();
    let played = bench.fake.0.borrow();
    assert!(
        !played
            .ran
            .iter()
            .any(|script| script.starts_with("input tap 520 350"))
    );
}

/// A network that refuses the phone is said to, and nothing is left over the list.
#[test]
fn a_refusal_of_this_network_is_the_error() {
    let bench = Bench::new(Played {
        refuses: true,
        ..takes_our_key()
    });
    let why = bench.joins().unwrap_err();
    assert!(why.contains("our network refused it"), "{why}");
    assert_eq!(bench.fake.0.borrow().over, None);
}
