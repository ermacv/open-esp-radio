//! The air between our radio and the kernel's: it carries each frame from the one to the other, ciphers and opens it, answers for
//! the receiver, and has trouble with one of them.
//!
//! **The time is the computer's.** Our cores take theirs as an argument, and are given that one: the air asks for its turn a
//! millisecond on and waits until that has gone by.

use std::time::Duration as Real;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::{Channel, ChannelWidth};
use oer_protocols_ieee80211_testing_radios::ether::End;
use oer_protocols_ieee80211_wire::frame::AddressFields;
use serde::{Deserialize, Serialize};

use crate::hwsim::Medium;
use crate::names::{Kind, Name, Names, Side, body_at, kind_of};
use crate::numbers::{Kernels, Sent, To, Way, text_of};
use crate::seal::{Unsealed, opened, sealed, timed, without_a_country};
use crate::space::{Program, Radio};

/// What the air does with one frame.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Trouble {
    /// Its receiver acknowledged it, and nobody reads it.
    Lost,
    Twice,
    Late,
}

impl Trouble {
    pub const ALL: [Self; 3] = [Self::Lost, Self::Twice, Self::Late];
}

/// How much later a late frame is heard.
const LATE: Duration = Duration::from_millis(30);
/// What a frame takes of the air. The kernel gives all that waited at once, and a receiver has room for what the air brings in a
/// time and not for that.
const AIRTIME: Duration = Duration::from_micros(300);
/// How often the air has its turn, and the kernel's side sends.
const TURN: Duration = Duration::from_millis(1);
const TURNS_OF_A_DATAGRAM: u32 = 50;

/// What the tool has the other side do in a run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Does {
    Starts,
    Commands(&'static str),
}

/// A frame of an exchange, and when it went, in milliseconds.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Went {
    pub name: Name,
    pub at: u64,
}

/// A datagram of the kernel's as it left that one.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Left {
    pub at: u64,
    /// The TID that numbers the frame, of one with QoS.
    pub tid: Option<u8>,
    pub sequence: u16,
    /// A frame of this TID with a later number had left before it: the kernel overtook itself.
    pub overtaken: bool,
    /// Another datagram of this TID had left with the same number: two processors of the kernel's took it at once. Its receiver
    /// has to take the second for a repeat of the first (IEEE Std 802.11-2024, 10.3.2.14).
    pub twin: bool,
    pub to: To,
    pub number: u32,
}

/// What a run showed of the air and of the other side.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Heard {
    pub went: Vec<Went>,
    /// The trouble was had.
    pub troubled: bool,
    /// What was not under the key that our port held for it, or had none there.
    pub unsealed: Vec<String>,
    /// The lines of the other side's program, each with its time.
    pub said: Vec<(u64, String)>,
    /// In which millisecond the program first had a link, its port open.
    pub linked: Option<u64>,
    /// What the kernel's side sent, and what came to it.
    pub sent: Sent,
    pub came: Way,
    /// What of it left the kernel's radio.
    pub left: Vec<Left>,
    /// What the tool asked and was refused.
    pub refused: Vec<String>,
}

enum Flies {
    ToOurs(Channel, Vec<u8>),
    ToTheirs(u32, Vec<u8>),
}

/// How the other side's program is started.
pub type Starts<'a> = dyn FnMut(&Radio) -> Result<Program, String> + 'a;

pub struct Air<'a> {
    pub medium: Medium,
    pub radio: Radio,
    pub program: Option<Program>,
    pub starts: &'a mut Starts<'a>,
    pub kernels: Kernels,
    /// Our radio's address.
    pub ours: [u8; 6],
    pub trouble: Option<(Name, Trouble)>,
    names: Names,
    /// What is to be heard, each from its time on.
    late: Vec<(Instant, Flies)>,
    /// Until when the air is taken by what goes to our side.
    taken: Instant,
    pub heard: Heard,
}

/// The frequency of the channel of this `number` in MHz, and back.
pub fn mhz_of(number: u8) -> u32 {
    u32::from(number).saturating_mul(5).saturating_add(2_407)
}

/// Whether the sequence number `one` is before `other` (IEEE Std 802.11-2024, 10.3.2.14): less than half a turn.
const fn is_behind(one: u16, other: u16) -> bool {
    let since = other.wrapping_sub(one) & 0xfff;
    since != 0 && since < 0x800
}

fn channel_of(mhz: u32) -> Option<Channel> {
    let number = u8::try_from(mhz.checked_sub(2_407)? / 5).ok()?;
    Channel::ghz2_4(number, ChannelWidth::Mhz20).ok()
}

impl<'a> Air<'a> {
    pub fn new(
        (medium, radio, kernels): (Medium, Radio, Kernels),
        starts: &'a mut Starts<'a>,
        ours: [u8; 6],
        trouble: Option<(Name, Trouble)>,
    ) -> Self {
        Self {
            medium,
            radio,
            program: None,
            starts,
            kernels,
            ours,
            trouble,
            names: Names::default(),
            late: Vec::new(),
            taken: Instant::EPOCH,
            heard: Heard::default(),
        }
    }

    /// Carry what goes until `until` from the beginning, and have the other side do what `script` says, each from its
    /// millisecond on.
    pub async fn carries(
        &mut self,
        end: &End,
        script: &[(u32, Does)],
        until: Duration,
    ) -> Result<(), String> {
        let begins = end.rests(Instant::EPOCH).await;
        let real = std::time::Instant::now();
        let mut script = script.iter().peekable();
        let mut now = begins;
        for turn in 0_u32.. {
            let since = now.saturating_duration_since(begins);
            if since >= until {
                break;
            }
            let at = since.as_micros() / 1_000;
            while let Some((_, does)) = script.next_if(|(from, _)| u64::from(*from) <= at) {
                self.does(*does, at)?;
            }
            for comes in end.hears(now) {
                self.ours_went((comes.on, comes.frame, &comes.keys), now, at)?;
            }
            self.late_ones(end, now)?;
            if turn.is_multiple_of(TURNS_OF_A_DATAGRAM) {
                self.kernels.says(at);
            }
            self.kernels.hears();
            self.reads(at);
            // The kernel's side has the time that our radio is given next.
            let next = now.saturating_add(TURN);
            let due = Real::from_micros(next.saturating_duration_since(begins).as_micros());
            loop {
                let left = due.saturating_sub(real.elapsed());
                for sent in self.medium.takes(left)? {
                    self.theirs_went(end, &sent, now, at)?;
                }
                if left.is_zero() {
                    break;
                }
            }
            now = end.rests(next).await;
        }
        self.heard.came = self.kernels.came.clone();
        self.heard.sent = self.kernels.sent.clone();
        Ok(())
    }

    fn does(&mut self, does: Does, at: u64) -> Result<(), String> {
        match does {
            Does::Starts => self.program = Some((self.starts)(&self.radio)?),
            Does::Commands(command) => {
                let program = self.program.as_ref().ok_or("no program runs yet")?;
                let answer = program.commands(command)?;
                if answer.trim() != "OK" {
                    let refused = format!("{at}: {command}: {}", answer.trim());
                    self.heard.refused.push(refused);
                }
            }
        }
        Ok(())
    }

    fn reads(&mut self, at: u64) {
        /// By these a program says that its interface is up, and with that the kernel knows our address again.
        const UP: [&str; 2] = ["AP-ENABLED", "CTRL-EVENT-CONNECTED"];
        /// By these a program says that it has a link.
        const LINKED: [&str; 2] = ["AP-STA-CONNECTED", "CTRL-EVENT-CONNECTED"];
        let Some(program) = &mut self.program else {
            return;
        };
        for line in program.says() {
            // It says so before it opens its port, in one go with it. It does one thing at a time, so what it answers now it
            // answers behind that.
            if self.heard.linked.is_none() && LINKED.iter().any(|linked| line.contains(linked)) {
                match program.commands("PING") {
                    Ok(_) => self.heard.linked = Some(at),
                    Err(why) => self.heard.refused.push(format!("{at}: {why}")),
                }
            }
            if UP.iter().any(|up| line.contains(up))
                && let Err(why) = self.radio.knows(self.ours)
            {
                self.heard.refused.push(format!("{at}: {why}"));
            }
            self.heard.said.push((at, line));
        }
    }

    /// The name of `frame`, in the clear, where it is of an exchange: it is told.
    fn named(&mut self, side: Side, frame: &[u8], at: u64) -> Option<Name> {
        let kind: Kind = kind_of(frame);
        if !kind.is_of_an_exchange() {
            return None;
        }
        let name = self.names.next(side, kind);
        self.heard.went.push(Went { name, at });
        Some(name)
    }

    /// What the air does with the frame of this `name`.
    fn trouble(&mut self, name: Option<Name>) -> Option<Trouble> {
        let (troubled, trouble) = self.trouble?;
        if name != Some(troubled) {
            return None;
        }
        self.heard.troubled = true;
        Some(trouble)
    }

    fn ours_went(
        &mut self,
        (on, frame, keys): (
            Channel,
            Vec<u8>,
            &oer_protocols_ieee80211_testing_radios::ether::Keys,
        ),
        now: Instant,
        at: u64,
    ) -> Result<(), String> {
        let name = self.named(Side::Ours, &frame, at);
        let mut air = match sealed(without_a_country(frame), keys) {
            Ok(air) => air,
            Err(why) => {
                self.heard
                    .unsealed
                    .push(format!("{at}: ours, {name:?}: {why:?}"));
                return Ok(());
            }
        };
        timed(&mut air, now.as_micros());
        let mhz = mhz_of(on.number());
        let radio = self.radio.in_the_simulator();
        match self.trouble(name) {
            None => self.medium.hears(&radio, mhz, &air),
            Some(Trouble::Lost) => Ok(()),
            Some(Trouble::Twice) => {
                self.medium.hears(&radio, mhz, &air)?;
                self.medium.hears(&radio, mhz, &air)
            }
            Some(Trouble::Late) => {
                let flies = Flies::ToTheirs(mhz, air);
                self.late.push((now.saturating_add(LATE), flies));
                Ok(())
            }
        }
    }

    fn theirs_went(
        &mut self,
        end: &End,
        sent: &crate::hwsim::Sent,
        now: Instant,
        at: u64,
    ) -> Result<(), String> {
        let addresses = AddressFields::parse(&sent.frame);
        let receiver = addresses.map(|addresses| addresses.receiver());
        let ours = receiver.is_ok_and(|receiver| receiver.octets() == self.ours);
        self.medium.went(sent, ours)?;
        let Some(on) = channel_of(sent.mhz) else {
            return Ok(());
        };
        let frame = match opened(sent.frame.clone(), &end.others_keys()) {
            Ok(frame) => frame,
            // Our port has no key for it yet: it comes as it is, and proves nothing.
            Err(Unsealed::NoKey) => {
                self.goes_to_ours(now, on, sent.frame.clone());
                return Ok(());
            }
            Err(why @ Unsealed::DoesNotFit) => {
                self.heard.unsealed.push(format!("{at}: theirs: {why:?}"));
                return Ok(());
            }
        };
        self.leaves(&frame, at);
        let name = self.named(Side::Theirs, &frame, at);
        match self.trouble(name) {
            None => self.goes_to_ours(now, on, frame),
            Some(Trouble::Lost) => {}
            Some(Trouble::Twice) => {
                self.goes_to_ours(now, on, frame.clone());
                self.goes_to_ours(now, on, frame);
            }
            Some(Trouble::Late) => {
                let flies = Flies::ToOurs(on, frame);
                self.late.push((now.saturating_add(LATE), flies));
            }
        }
        Ok(())
    }

    /// Note the datagram of `frame`, which leaves the kernel's radio at `at`, if it has one of ours.
    fn leaves(&mut self, frame: &[u8], at: u64) {
        /// LLC and SNAP before IPv4.
        const IPV4: [u8; 8] = [0xaa, 0xaa, 3, 0, 0, 0, 8, 0];
        let body = body_at(frame).and_then(|at| frame.get(at..));
        let packet = body.and_then(|body| body.strip_prefix(&IPV4));
        let Some((to, number)) = packet.and_then(text_of) else {
            return;
        };
        let word = |at: usize| Some(u16::from_le_bytes(*frame.get(at..)?.first_chunk()?));
        let Some(sequence) = word(22).map(|control| control >> 4) else {
            return;
        };
        let qos = frame.first().is_some_and(|first| first & 0x80 != 0);
        let tid = word(24)
            .filter(|_| qos)
            .and_then(|control| u8::try_from(control & 0xf).ok());
        let overtaken = self
            .heard
            .left
            .iter()
            .any(|left| left.tid == tid && is_behind(sequence, left.sequence));
        let twin = self.heard.left.iter().any(|left| {
            (left.tid, left.sequence) == (tid, sequence) && (left.to, left.number) != (to, number)
        });
        self.heard.left.push(Left {
            at,
            tid,
            sequence,
            overtaken,
            twin,
            to,
            number,
        });
    }

    /// `frame` goes to our side as the air is free for it.
    fn goes_to_ours(&mut self, now: Instant, on: Channel, frame: Vec<u8>) {
        let from = self.taken.max(now);
        self.taken = from.saturating_add(AIRTIME);
        self.late.push((from, Flies::ToOurs(on, frame)));
    }

    fn late_ones(&mut self, end: &End, now: Instant) -> Result<(), String> {
        let radio = self.radio.in_the_simulator();
        self.late.sort_by_key(|(at, _)| *at);
        for (_, flies) in self.late.extract_if(.., |(at, _)| *at <= now) {
            match flies {
                Flies::ToOurs(on, frame) => end.sends(now, on, &frame),
                Flies::ToTheirs(mhz, frame) => self.medium.hears(&radio, mhz, &frame)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_behind_another_over_the_turn_too() {
        assert!(is_behind(4_095, 1) && is_behind(3, 4));
        assert!(!is_behind(1, 4_095) && !is_behind(4, 4));
    }

    #[test]
    fn a_channel_has_its_frequency() {
        for (number, mhz) in [(1, 2_412), (6, 2_437), (13, 2_472)] {
            let channel = Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap();
            assert_eq!(mhz_of(number), mhz);
            assert_eq!(channel_of(mhz), Some(channel));
        }
        assert_eq!(channel_of(5_180), None);
    }
}
