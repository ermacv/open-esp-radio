//! The station of `measured` on a channel that others hold: two boards more, one of which sends to the other frames
//! alone, each so long behind the last that they take a share of the air.

use std::time::Duration;

use oer_hil_host_air::{Fcs, Records, radiotap};
use oer_hil_host_harness::{
    Case, Cause, Cx, Failure, Group, Main, Need, Operating, Operation, Role, Scenario, check,
};
use oer_hil_services_wifi_port::{
    BringUp, BroughtUp, Category, Join, Joined, Long, Move, Moved, Pace, Protection, Rate, RateSet,
    Request as PairRequest, Reserves, Send, Sent, SetRate, Stay, Traffic, Width,
};
use oer_lab_records::laptop::LaptopOperation;
use oer_lab_records::readiness::LAPTOP;
use oer_lab_records::router::CaptureWidth;
use oer_protocols_host_link_wire::Service as _;
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::KEYS;
use crate::measured::{Ways, beside_a_pair};
use crate::network::{CHANNEL, WIDE_NEEDS};
use crate::station::DUT;

/// The board that sends, an access point, and the one that answers it.
const SENDS: &str = "ap";
const ANSWERS: &str = "b";
const PROBE: &str = "esp32s31-port";
const ROLES: &[Role] = &[
    Role::new(DUT, "hil-station-two-harts", &KEYS),
    Role::new(SENDS, PROBE, &[PairRequest::KEYS]),
    Role::new(ANSWERS, PROBE, &[PairRequest::KEYS]),
];
const SCENARIO: Scenario =
    Scenario::with_roles("station-beside-others", ROLES).using_air_exclusively();

const NEEDS: [Need; 3] = {
    let [router, air] = WIDE_NEEDS;
    [router, air, Need::Exclusive(LAPTOP)]
};

const BRING_UP: Duration = Duration::from_secs(20);
const STEP: Duration = Duration::from_secs(10);
/// How long the laptop may take to listen, and to end.
const READY: Duration = Duration::from_secs(30);
const END: Duration = Duration::from_secs(40);
/// The frames of one question to the pair, its most.
const FRAMES: u16 = oer_hil_services_wifi_port::MOST_FRAMES;

/// Where the pair is.
#[derive(Clone, Copy)]
enum Place {
    /// 20 MHz wide on the station's primary channel.
    Primary,
    /// 20 MHz wide on its secondary, four channels below.
    Secondary,
    /// As the station, 40 MHz wide.
    Wide,
}

/// A full frame at MCS 0 with its answer and the wait before it: 2.1 ms at 20 MHz and 1.1 at 40. How often one goes for 40
/// and for 70 parts of a hundred of the air.
#[derive(Clone, Copy)]
enum Share {
    Forty,
    Seventy,
}

const fn every(place: Place, share: Share) -> Duration {
    Duration::from_micros(match (place, share) {
        (Place::Primary | Place::Secondary, Share::Forty) => 5_250,
        (Place::Primary | Place::Secondary, Share::Seventy) => 3_000,
        (Place::Wide, Share::Forty) => 2_750,
        (Place::Wide, Share::Seventy) => 1_570,
    })
}

/// Who holds the air beside the station.
pub enum Beside {
    Nobody,
    Pair {
        every: Duration,
        first: u16,
        frames: u32,
        acknowledged: u32,
    },
}

impl Beside {
    /// The pair begins, where `place` says.
    fn pair(cx: &mut Cx<'_>, place: Place, share: Share) -> Result<Self, Failure> {
        for role in [SENDS, ANSWERS] {
            cx.device(role)?.reset()?;
        }
        let BroughtUp::Up { access_point, .. } = up(cx, SENDS)? else {
            return Err(Failure::NotJudged(
                Cause::Stand,
                format!("{SENDS} is not up"),
            ));
        };
        let BroughtUp::Up { station, .. } = up(cx, ANSWERS)? else {
            return Err(Failure::NotJudged(
                Cause::Stand,
                format!("{ANSWERS} is not up"),
            ));
        };
        for (role, peer) in [(SENDS, station), (ANSWERS, access_point)] {
            let link = Join {
                at: 0,
                peer,
                protection: Protection::Open,
                traffic: Traffic::Qos,
                reserves: Reserves::Nothing,
            };
            let joined = cx.device(role)?.call(link, STEP)?;
            check(joined == Joined::Joined, format!("{role}: {joined:?}"))?;
        }
        let (to, width) = match place {
            Place::Primary => (CHANNEL, Width::Mhz20),
            Place::Secondary => (CHANNEL - 4, Width::Mhz20),
            Place::Wide => (CHANNEL, Width::Mhz40),
        };
        for role in [SENDS, ANSWERS] {
            let stay = Stay::Home;
            let moved = cx.device(role)?.call(Move { to, width, stay }, STEP)?;
            check(
                matches!(moved, Moved::Moved { .. }),
                format!("{role}: to {to}: {moved:?}"),
            )?;
        }
        let rate = Rate::Ht { mcs: 0, width };
        let set = cx.device(SENDS)?.call(SetRate { rate }, STEP)?;
        check(set == RateSet::Set, format!("{SENDS}: {set:?}"))?;
        Ok(Self::Pair {
            every: every(place, share),
            first: 0,
            frames: 0,
            acknowledged: 0,
        })
    }

    /// The next frames of the pair, until they went.
    fn goes(&mut self, cx: &mut Cx<'_>) -> Result<(), Failure> {
        let Self::Pair {
            every,
            first,
            frames,
            acknowledged,
        } = self
        else {
            std::thread::sleep(Duration::from_millis(20));
            return Ok(());
        };
        let micros = u16::try_from(every.as_micros())
            .map_err(|_| Failure::Defect(format!("no request sends every {every:?}")))?;
        let asked = Send {
            to: 0,
            first: *first,
            frames: FRAMES,
            long: Long::Full,
            pace: Pace::Every { micros },
            category: Category::BestEffort,
        };
        // One that the air holds back for longer than the probe's patience is hung, and the next question goes on.
        let settled = match cx.device(SENDS)?.call(asked, STEP)? {
            Sent::Sent(settled) | Sent::Hung(settled) => settled,
            other => {
                return Err(Failure::NotJudged(
                    Cause::Stand,
                    format!("{SENDS}: {other:?}"),
                ));
            }
        };
        *first = first.wrapping_add(FRAMES);
        *frames = frames.saturating_add(FRAMES.into());
        *acknowledged = acknowledged.saturating_add(settled.acknowledged.into());
        Ok(())
    }

    /// The frames that it sent since this was asked last, and those that were acknowledged.
    pub fn told(&mut self) -> serde_json::Value {
        match self {
            Self::Nobody => json!("nobody"),
            Self::Pair {
                frames,
                acknowledged,
                ..
            } => json!({
                "frames": std::mem::take(frames),
                "acknowledged": std::mem::take(acknowledged),
            }),
        }
    }
}

fn up(cx: &mut Cx<'_>, role: &str) -> Result<BroughtUp, Failure> {
    cx.device(role)?.call(BringUp {}, BRING_UP)
}

impl oer_hil_host_echo::link::Beside for Beside {
    fn while_it_goes<T: core::marker::Send>(
        &mut self,
        cx: &mut Cx<'_>,
        work: impl FnOnce() -> T + core::marker::Send,
    ) -> Result<T, Failure> {
        std::thread::scope(|scope| {
            let works = scope.spawn(work);
            while !works.is_finished() {
                self.goes(cx)?;
            }
            works
                .join()
                .map_err(|_| Failure::Defect("the case's own thread ended".to_owned()))
        })
    }
}

/// The laptop's ear, on the primary channel: the router's answers go there, 20 MHz wide.
pub struct Ear(Operating);

/// What is kept of each frame: radiotap, and a BlockAck whole.
const KEPT: u16 = 128;

impl Ear {
    pub fn begins(cx: &mut Cx<'_>) -> Result<Self, Failure> {
        let request = LaptopOperation::Listen {
            channel: CHANNEL,
            width: CaptureWidth::Ht20,
            octets: KEPT,
        };
        let listening = cx.operate("answers.pcap", Operation::Laptop { request })?;
        listening.ready(READY)?;
        Ok(Self(listening))
    }

    /// It ends: the BlockAcks for `station` that it heard, so many at the least.
    pub fn ends(self, station: Eui48) -> Result<u64, Failure> {
        let given = self.0.end(END)?;
        let file = std::fs::read(&given.file).map_err(|error| {
            Failure::NotJudged(Cause::Stand, format!("{}: {error}", given.file.display()))
        })?;
        let records = Records::new(&file).map_err(|error| {
            Failure::NotJudged(Cause::Evidence, format!("the capture: {error}"))
        })?;
        let mut heard = 0_u64;
        for record in records {
            let record = record.map_err(|error| {
                Failure::NotJudged(Cause::Evidence, format!("the capture: {error}"))
            })?;
            let Some(received) = radiotap::read(record.octets) else {
                continue;
            };
            if received.fcs != Fcs::Failed && is_block_ack_for(received.frame, station) {
                heard = heard.saturating_add(1);
            }
        }
        Ok(heard)
    }
}

/// Whether `frame` is a BlockAck for `station`: the subtype and the receiver's address behind the Duration field (IEEE Std
/// 802.11-2024, 9.3.1.8).
fn is_block_ack_for(frame: &[u8], station: Eui48) -> bool {
    frame.first() == Some(&0x94) && frame.get(4..10) == Some(&station.octets()[..])
}

macro_rules! rows {
    ($($name:literal: $of:ident = $ways:ident, $beside:expr;)*) => {
        $(fn $of(cx: &mut Cx<'_>) -> Result<(), Failure> {
            beside_a_pair(cx, Ways::$ways, $beside)
        })*
        const CASES: &[Case] = &[$(Case { name: $name, within: Duration::from_secs(120), run: $of }),*];
    };
}

fn nobody(_: &mut Cx<'_>) -> Result<Beside, Failure> {
    Ok(Beside::Nobody)
}

rows! {
    "alone-sends": alone_sends = Sends, nobody;
    "alone-receives": alone_receives = Receives, nobody;
    "alone-both-ways": alone_both = Both, nobody;
    "primary-40-sends": primary_40_sends = Sends, |cx| Beside::pair(cx, Place::Primary, Share::Forty);
    "primary-40-receives": primary_40_receives = Receives, |cx| Beside::pair(cx, Place::Primary, Share::Forty);
    "primary-40-both-ways": primary_40_both = Both, |cx| Beside::pair(cx, Place::Primary, Share::Forty);
    "primary-70-sends": primary_70_sends = Sends, |cx| Beside::pair(cx, Place::Primary, Share::Seventy);
    "primary-70-receives": primary_70_receives = Receives, |cx| Beside::pair(cx, Place::Primary, Share::Seventy);
    "primary-70-both-ways": primary_70_both = Both, |cx| Beside::pair(cx, Place::Primary, Share::Seventy);
    "secondary-40-sends": secondary_40_sends = Sends, |cx| Beside::pair(cx, Place::Secondary, Share::Forty);
    "secondary-40-receives": secondary_40_receives = Receives, |cx| Beside::pair(cx, Place::Secondary, Share::Forty);
    "secondary-40-both-ways": secondary_40_both = Both, |cx| Beside::pair(cx, Place::Secondary, Share::Forty);
    "secondary-70-sends": secondary_70_sends = Sends, |cx| Beside::pair(cx, Place::Secondary, Share::Seventy);
    "secondary-70-receives": secondary_70_receives = Receives, |cx| Beside::pair(cx, Place::Secondary, Share::Seventy);
    "secondary-70-both-ways": secondary_70_both = Both, |cx| Beside::pair(cx, Place::Secondary, Share::Seventy);
    "wide-40-sends": wide_40_sends = Sends, |cx| Beside::pair(cx, Place::Wide, Share::Forty);
    "wide-40-receives": wide_40_receives = Receives, |cx| Beside::pair(cx, Place::Wide, Share::Forty);
    "wide-40-both-ways": wide_40_both = Both, |cx| Beside::pair(cx, Place::Wide, Share::Forty);
    "wide-70-sends": wide_70_sends = Sends, |cx| Beside::pair(cx, Place::Wide, Share::Seventy);
    "wide-70-receives": wide_70_receives = Receives, |cx| Beside::pair(cx, Place::Wide, Share::Seventy);
    "wide-70-both-ways": wide_70_both = Both, |cx| Beside::pair(cx, Place::Wide, Share::Seventy);
}

/// The program of the scenario `station-beside-others`.
pub fn main() -> Main {
    let group =
        Group::built(&[(DUT, &["speed"]), (SENDS, &["access-point"])], CASES).leasing(&NEEDS);
    oer_hil_host_harness::main(&SCENARIO, &[group])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_told_by_its_subtype_and_its_receiver() {
        let station = Eui48::new([2, 0, 0, 0, 0, 1]);
        let mut frame = vec![0x94, 0, 0, 0];
        frame.extend(station.octets());
        frame.extend([0; 22]);
        assert!(is_block_ack_for(&frame, station));
        assert!(!is_block_ack_for(&frame, Eui48::new([2, 0, 0, 0, 0, 2])));
        assert!(!is_block_ack_for(&frame[..9], station), "cut off");
        frame[0] = 0x84;
        assert!(!is_block_ack_for(&frame, station), "a request");
    }
}
