use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use oer_host_os_files::{FileSystem as _, Memory};

use super::*;
use crate::script::Passphrase;

/// A phone that is played: what it is offered, and what it is joined to.
#[derive(Default)]
struct Played {
    now: Duration,
    /// Not on USB.
    away: bool,
    off: bool,
    /// It hears our network from this scan on.
    heard_from: u32,
    scans: u32,
    /// The passphrase that the network takes.
    takes: Option<&'static str>,
    /// Its DHCP never answers.
    mute: bool,
    /// Its owner has not allowed what the shell offers.
    asks_its_owner: bool,
    /// How many withdrawals it misses.
    deaf: u32,
    /// By what it is offered our network, in the words of the command: `open`, or a passphrase.
    offered: Option<String>,
    joined: bool,
    /// Every script that it ran.
    ran: Vec<String>,
}

const NAME: &str = "oer-phone-1a";
const KEY: &str = "0123456789abcdef";
const LEDGER: &str = "/state/phone.json";

#[derive(Clone, Default)]
struct Fake(Rc<RefCell<Played>>);

impl Played {
    fn looks(&mut self) {
        self.scans += 1;
        let fits = match &self.offered {
            Some(key) => key == self.takes.unwrap_or("open"),
            None => false,
        };
        self.joined |= fits && !self.asks_its_owner && self.scans > self.heard_from;
    }
}

impl Shell for Fake {
    fn run(&mut self, script: &str, _: Duration) -> Result<String> {
        let mut played = self.0.borrow_mut();
        if played.away {
            return Err("the phone is not on USB".to_owned());
        }
        played.ran.push(script.to_owned());
        let first = |what: &str| script.starts_with(what);
        Ok(if first("s=$(cmd wifi status") {
            if played.off {
                "off\n".to_owned()
            } else if played.joined && script.contains(NAME) {
                let address = if played.mute {
                    "0.0.0.0"
                } else {
                    "10.231.0.17"
                };
                format!(
                    "ours {NAME}\nIP: /{address}\nSecurity type: 2\nSupplicant state: COMPLETED\n\
                     Frequency: 2472MHz\n"
                )
            } else {
                "another\n".to_owned()
            }
        } else if first("cmd wifi add-suggestion ") {
            let words = script.split_whitespace().collect::<Vec<_>>();
            assert_eq!(words[3], NAME);
            played.offered = Some(words[if words[4] == "open" { 4 } else { 5 }].to_owned());
            played.looks();
            String::new()
        } else if first("cmd wifi start-scan") {
            played.looks();
            String::new()
        } else if first("cmd wifi remove-suggestion ") && script.contains(NAME) {
            if played.deaf > 0 {
                played.deaf -= 1;
            } else {
                (played.offered, played.joined) = (None, false);
            }
            String::new()
        } else if first("s=$(cmd wifi list-suggestions") && script.contains(NAME) {
            match played.offered {
                Some(_) => "offered\n".to_owned(),
                None => String::new(),
            }
        } else if script == script::WIFI_ON {
            played.off = false;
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
        self.phone()
            .join(&Name::new(NAME).unwrap(), Key::Wpa2(&key))
    }

    fn has_nothing(&self) -> bool {
        let played = self.fake.0.borrow();
        played.offered.is_none() && !played.joined && self.ledger().read().unwrap().is_nothing()
    }
}

fn takes_our_key() -> Played {
    Played {
        takes: Some(KEY),
        ..Played::default()
    }
}

#[test]
fn the_phone_joins_what_it_is_offered_and_forgets_it() {
    let bench = Bench::new(takes_our_key());
    bench.phone().is_ready().unwrap();
    let joined = bench.joins().unwrap();
    assert_eq!(joined.link.address, Some(Ipv4Addr::new(10, 231, 0, 17)));
    assert_eq!(bench.phone().state().unwrap(), PhoneWifi::Ours(joined.link));
    assert_eq!(bench.ledger().read().unwrap().networks, [NAME]);
    bench.phone().forget(&Name::new(NAME).unwrap()).unwrap();
    assert!(bench.has_nothing());
}

#[test]
fn an_open_network_needs_no_passphrase() {
    let bench = Bench::new(Played::default());
    let name = Name::new(NAME).unwrap();
    bench.phone().join(&name, Key::Open).unwrap();
    bench.phone().settle().unwrap();
    assert!(bench.has_nothing());
}

/// A network that started a moment ago is in no scan yet: the phone looks again.
#[test]
fn a_network_that_is_heard_late_is_joined() {
    let bench = Bench::new(Played {
        heard_from: 3,
        ..takes_our_key()
    });
    bench.joins().unwrap();
    assert_eq!(bench.fake.0.borrow().scans, 4);
}

/// Each joining that does not come to an address ends in its time with what the phone was at, and its offer is taken back by
/// the lease's end.
#[test]
fn a_joining_that_fails_says_where_the_phone_is_and_leaves_nothing() {
    for (played, says) in [
        (
            Played {
                takes: Some("another-key"),
                ..Played::default()
            },
            "on another network",
        ),
        (
            Played {
                mute: true,
                ..takes_our_key()
            },
            "it joined and has none",
        ),
        (
            Played {
                asks_its_owner: true,
                ..takes_our_key()
            },
            "allowed once, on its screen",
        ),
    ] {
        let bench = Bench::new(played);
        let why = bench.joins().unwrap_err();
        assert!(why.contains(says) && !why.contains(KEY), "{why}");
        assert_eq!(bench.fake.0.borrow().now, JOINS);
        bench.phone().settle().unwrap();
        assert!(bench.has_nothing());
    }
}

#[test]
fn a_phone_whose_wi_fi_is_off_has_it_on_at_the_grant() {
    let bench = Bench::new(Played {
        off: true,
        ..takes_our_key()
    });
    bench.phone().is_ready().unwrap();
    assert!(!bench.fake.0.borrow().off);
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
    assert!(bench.has_nothing());
}

/// The offer is looked for behind its withdrawal: one that stands is no success.
#[test]
fn an_offer_that_stands_is_taken_back_again_and_told_where_it_stays() {
    for (deaf, goes) in [(4, true), (5, false)] {
        let bench = Bench::new(takes_our_key());
        bench.joins().unwrap();
        bench.fake.0.borrow_mut().deaf = deaf;
        assert_eq!(bench.phone().settle().is_ok(), goes, "{deaf}");
        assert_eq!(bench.has_nothing(), goes);
    }
}

/// The ledger is written before the phone is touched: where it cannot be, the phone is not.
#[test]
fn a_ledger_that_cannot_be_written_leaves_the_phone_untouched() {
    let bench = Bench::new(takes_our_key());
    bench.fs.fail(
        oer_host_os_files::Operation::Rename,
        oer_host_os_files::Fault::Refuse(oer_host_os_files::Errno::ACCESS),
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
