//! A radio's level of the test's own: it runs, moves, halts and releases as the radio's lane says and does
//! what the station's commands ask, one at a time, so that a test may have it do one between any two reads.

use std::vec::Vec;

use oer_portable_memory_hand_over::Scope;
use oer_portable_time_values::Instant;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::Signal;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Channel, FrameRoom, FrontLength, RetuneCause, RxHead, RxMeta, StartFailure, VifRole,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    Done, EmptyRooms, EndWord, FrameEnd, FrameKeys, FrameOf, Readers, StationWord, Then, Unsent,
};
use oer_protocols_ieee80211_core_datapath::heard::{Class, Given, Heard, Units};
use oer_protocols_ieee80211_core_installation::Unreached;
use oer_protocols_ieee80211_core_installation::keeper::{
    NotMoved, NotStarted, RadioAnswer, RadioEndWord, RadioWord,
};
use oer_protocols_ieee80211_core_installation::mover::{Move, NotBegun};
use oer_protocols_ieee80211_core_roles_sta::machine::STA_FRAME_CAPACITY;
use oer_protocols_ieee80211_runtime::radio;
use oer_protocols_ieee80211_testing_model::ModelMeta;

use crate::network::{Air, BSSID, Network};
use crate::stand::{Act, Level, Pace, Radio, RadioSide, Stands, did};

/// A frame's room, of no port.
pub struct Block(Vec<u8>);

impl FrameRoom for Block {
    fn front(&self) -> FrontLength {
        FrontLength::ZERO
    }
    fn octets(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

/// The radio with this level.
pub struct ByScript;

impl Radio for ByScript {
    type Block = Block;
    type Unit = Vec<u8>;

    fn stands<'p, 'r, 's, 'u, R>(
        self,
        side: RadioSide<'p, 'r, 's, 'u, Block, Vec<u8>>,
        air: Air,
        body: impl FnOnce(&mut dyn Level, Block) -> R,
    ) -> (R, RadioSide<'p, 'r, 's, 'u, Block, Vec<u8>>) {
        let mut level = Scripted {
            side,
            air,
            on: None,
            run: None,
            released: false,
            lent: true,
            linked: false,
            fails: false,
            move_ends: MoveEnds::There,
            woke: false,
            opened: 0,
        };
        let shown = body(&mut level, Block(std::vec![0; STA_FRAME_CAPACITY]));
        (shown, level.side)
    }
}

/// What comes of the next move.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MoveEnds {
    There,
    Fails,
    Stays,
}

struct Scripted<'p, 'r, 's, 'u> {
    side: RadioSide<'p, 'r, 's, 'u, Block, Vec<u8>>,
    air: Air,
    on: Option<Channel>,
    run: Option<radio::RadioTicket<Scope<'r>>>,
    released: bool,
    /// The station has the block.
    lent: bool,
    linked: bool,
    /// The next start fails.
    fails: bool,
    move_ends: MoveEnds,
    /// It gave something between two reads, for which the controller is to be woken.
    woke: bool,
    /// How many handshakes were over with a delivered Message 4: each made a link, which stands as that
    /// end is read.
    opened: usize,
}

impl Level for Scripted<'_, '_, '_, '_> {
    fn acts(&mut self, act: Act) {
        self.woke |= match act {
            Act::Radio => self.takes_radio(),
            Act::Station => self.takes_station(),
            Act::MoveFails => {
                self.move_ends = MoveEnds::Fails;
                false
            }
            Act::MoveStays => {
                self.move_ends = MoveEnds::Stays;
                false
            }
            Act::Stops => {
                let runs = self.on.is_some();
                if runs {
                    self.over();
                }
                runs
            }
        };
    }

    fn serves(&mut self, pace: Pace) -> Signal {
        let mut acted = core::mem::take(&mut self.woke);
        while self.takes_radio() || self.takes_station() {
            acted = true;
            if pace == Pace::One {
                break;
            }
        }
        did(acted)
    }

    /// It does everything as it is asked.
    fn until(&mut self) -> Option<Instant> {
        None
    }

    fn is_now(&mut self, _: Instant) {}

    fn fails_the_next_start(&mut self) {
        self.fails = true;
    }

    fn air(&mut self) -> &mut Air {
        &mut self.air
    }

    fn farewell(&mut self) {
        let farewell = self.air.farewell();
        self.lands(farewell);
    }

    fn stands(&mut self) -> Stands {
        Stands {
            on: self.on.is_some(),
            linked: self.linked,
            serves: false,
            opened: Some(self.opened),
        }
    }
}

impl Scripted<'_, '_, '_, '_> {
    /// The run is over: its ticket goes up in front of what ended it.
    fn over(&mut self) {
        if let Some(ticket) = self.run.take() {
            self.side.radio.ends.raise(ticket, RadioEndWord::RunOver);
        }
        self.on = None;
        self.linked = false;
    }

    fn takes_radio(&mut self) -> bool {
        let Some((ticket, word)) = self.side.radio.commands.receive() else {
            return false;
        };
        assert!(!self.released, "nothing is asked of a released radio");
        let answer = match word {
            RadioWord::RunsTicket => {
                assert!(self.run.is_none(), "one run at a time");
                self.run = Some(ticket);
                return self.takes_radio();
            }
            RadioWord::Run(on) => {
                assert!(self.on.is_none(), "a run is asked of a stopped radio");
                if core::mem::take(&mut self.fails) {
                    self.over();
                    RadioAnswer::NotStarted(NotStarted::Unreached(Unreached::StartFailed(
                        StartFailure::Channel,
                    )))
                } else {
                    self.on = Some(on.channel());
                    RadioAnswer::Started
                }
            }
            RadioWord::Move(_) if self.on.is_none() => RadioAnswer::NotMoved(NotMoved::NoRun),
            RadioWord::Move(_) if self.move_ends != MoveEnds::There => RadioAnswer::NotMoved(
                match core::mem::replace(&mut self.move_ends, MoveEnds::There) {
                    MoveEnds::Fails => {
                        self.over();
                        NotMoved::Failed(Unreached::RetuneFailed(RetuneCause::Channel))
                    }
                    MoveEnds::There | MoveEnds::Stays => NotMoved::Stays(NotBegun::Late),
                },
            ),
            RadioWord::Move(Move::Home { to, .. }) => {
                self.on = Some(to.channel());
                RadioAnswer::Moved { next_beacon: None }
            }
            // It went and came home.
            RadioWord::Move(Move::Station { .. } | Move::Bss(_)) => {
                RadioAnswer::Moved { next_beacon: None }
            }
            RadioWord::Halt => {
                assert!(!self.linked, "a halt under a link");
                assert!(
                    self.side.station.commands.receive().is_none(),
                    "a halt with a command of the station's out"
                );
                self.over();
                RadioAnswer::Halted
            }
            RadioWord::Release(_) => {
                assert!(self.on.is_none(), "a release of a running radio");
                assert!(!self.lent, "the port waits for the block that it lent");
                assert!(
                    self.side.station.commands.receive().is_none(),
                    "a release with a command of the station's out"
                );
                self.released = true;
                RadioAnswer::Released
            }
        };
        self.side
            .radio
            .ends
            .raise(ticket, RadioEndWord::Answer(answer));
        true
    }

    fn takes_station(&mut self) -> bool {
        let Some((ticket, word)) = self.side.station.commands.receive() else {
            return false;
        };
        assert!(!self.released, "nothing is asked of a released radio");
        let runs = self.on.is_some();
        let done = if runs { Done::Done } else { Done::Stopped };
        let sent = if runs {
            FrameEnd::Delivered
        } else {
            FrameEnd::NotSent(Unsent::Stopped)
        };
        let end = match word {
            StationWord::Frame(mut given) => {
                let mpdu = given.mpdu().to_vec();
                let (block, before, then) = given.into_parts();
                self.opened += usize::from(runs && matches!(then, Then::Release));
                let after = match then {
                    Then::Keys(keys) => keys,
                    _ => FrameKeys::NONE,
                };
                if runs {
                    self.answers(&mpdu);
                }
                let (pairwise, group) = (
                    before.pairwise.or(after.pairwise),
                    before.group.or(after.group),
                );
                let rooms = EmptyRooms {
                    pairwise: pairwise.map(|room| room.vacate().1),
                    group: group.map(|room| room.vacate().1),
                };
                EndWord::Frame(sent, block, rooms)
            }
            StationWord::Ask(..) => EndWord::Asked(sent),
            StationWord::Agreement(..) => EndWord::Agreed(),
            StationWord::Watch(_) => panic!("a station without agreements watches nothing"),
            StationWord::Link(room) => {
                self.linked = runs;
                // EAPOL is of a link: an access point repeats a Message 1 that came before it.
                if runs && self.air.is == Network::Wpa2 {
                    let message = self.air.message1();
                    self.lands(message);
                }
                EndWord::Linked(done, room.vacate().1)
            }
            StationWord::Unlink() => {
                self.linked = false;
                EndWord::Unlinked()
            }
            StationWord::Release(_) => EndWord::Released(done),
            StationWord::Rest() => EndWord::Rested(done),
            StationWord::Receive(..) => EndWord::Receives(done),
            StationWord::He(_) => EndWord::He(done),
            StationWord::Is(..) => EndWord::Is(sent),
            StationWord::Return(block) => {
                drop(block);
                self.lent = false;
                EndWord::Returned()
            }
            StationWord::Stop() => {
                self.linked = false;
                EndWord::Stopped()
            }
        };
        self.side.station.ends.raise(ticket, end);
        true
    }

    fn answers(&mut self, mpdu: &[u8]) {
        // It stands outside time: what the network says by itself comes with the link.
        let on = self.on.expect("the radio sends as it runs");
        if let Some(answer) = self.air.hears(Instant::from_micros(0), on, mpdu) {
            self.lands(answer);
        }
    }

    /// A frame goes up, when a ticket is home for it.
    fn lands(&mut self, frame: Vec<u8>) {
        self.side.units.take_read();
        let on = self.on.expect("the radio hears as it runs");
        let meta = RxMeta::unavailable(on);
        let head = RxHead::of(&frame).expect("it has a head");
        let from = Eui48::new(BSSID);
        let Some(ticket) = self
            .side
            .units
            .desk
            .take(Class::Stranger, from, VifRole::Station)
        else {
            return;
        };
        let of = FrameOf::Stranger(Readers::One(VifRole::Station));
        let unit = Heard::new(
            (of, Class::Stranger),
            (head, ModelMeta(meta)),
            frame,
            ticket,
        );
        self.side.units.give(Given::Frame(unit));
    }
}
