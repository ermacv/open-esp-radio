//! What an access point's beacons said waits for a client that sleeps and for the group, and what went behind them.

use std::time::Duration;

use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_wire::element::{ElementId, Elements};
use oer_protocols_ieee80211_wire::frame::{AddressFields, FrameType, MacHeader, ManagementSubtype};
use oer_protocols_ieee80211_wire::station_beacon::{Among, BufferedTraffic, Tim};
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs};

/// The octets of a beacon before its Beacon Interval, and before its elements (IEEE Std 802.11-2024, 9.3.3.2).
const INTERVAL: usize = 24 + 8;
const ELEMENTS: usize = INTERVAL + 2 + 2;

/// Why a capture does not say what waited.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Untold {
    Capture(Refusal),
    /// Record `record`, counted from zero, is a beacon of the access point's whose TIM element was not kept: it says neither that
    /// something waits nor that nothing does.
    NoTim {
        record: u64,
    },
}

impl From<Refusal> for Untold {
    fn from(refusal: Refusal) -> Self {
        Self::Capture(refusal)
    }
}

impl std::fmt::Display for Untold {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Capture(refusal) => refusal.fmt(formatter),
            Self::NoTim { record } => {
                write!(formatter, "beacon {record} was kept without its TIM")
            }
        }
    }
}

/// The frames of one receiver, each once, by the last beacon before it and by what the client had said of its own sleep.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct Went {
    /// That beacon said that something waits for it.
    pub behind_its_bit: u32,
    /// It did not, and the client slept.
    pub to_one_asleep_unsaid: u32,
    /// It did not, and the client was awake: such a frame waits for nothing.
    pub to_one_awake: u32,
    /// The listener missed the beacon before it.
    pub behind_no_beacon: u32,
}

impl Went {
    const fn counts(&mut self, last: Option<bool>, asleep: bool) {
        let count = match (last, asleep) {
            (None, _) => &mut self.behind_no_beacon,
            (Some(true), _) => &mut self.behind_its_bit,
            (Some(false), true) => &mut self.to_one_asleep_unsaid,
            (Some(false), false) => &mut self.to_one_awake,
        };
        *count = count.saturating_add(1);
    }
}

/// What the beacons said, and what went behind them (IEEE Std 802.11-2024, 11.2.3).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct Waits {
    /// The beacons heard, those that said the client's bit, and the most of them one behind the other until a frame to it.
    pub beacons: u32,
    pub with_its_bit: u32,
    pub longest_until_a_frame: u32,
    /// The beacons that said that the group's wait.
    pub with_the_group_s: u32,
    /// The data frames to the client, and to the group.
    pub to_it: Went,
    pub to_the_group: Went,
}

struct Last {
    at: Duration,
    /// Until when what goes goes behind it, and behind no later one that was missed.
    until: Duration,
    its: bool,
    the_group_s: bool,
}

impl Waits {
    /// Of `client`, who has the identifier `association` at `access_point`, in the capture `octets`.
    ///
    /// # Errors
    /// It is no pcap file of radiotap, or it is cut; or a beacon was kept without its TIM.
    pub fn of(
        octets: &[u8],
        access_point: Eui48,
        (client, association): (Eui48, u16),
    ) -> Result<Self, Untold> {
        let mut waits = Self::default();
        let (mut last, mut asleep, mut until_a_frame) = (None::<Last>, false, 0_u32);
        for (number, record) in (0_u64..).zip(Records::new(octets)?) {
            let record = record?;
            let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
            else {
                continue;
            };
            let Ok(addresses) = AddressFields::parse(received.frame) else {
                continue;
            };
            let control = addresses.control();
            if addresses.transmitter() == Some(client) && control.kind() == FrameType::Data {
                asleep = control.power_management();
            }
            if addresses.transmitter() != Some(access_point) {
                continue;
            }
            match control.kind() {
                FrameType::Management
                    if control.management_subtype() == ManagementSubtype::Beacon =>
                {
                    let (interval, tim) =
                        read(received.frame).ok_or(Untold::NoTim { record: number })?;
                    let its = tim.says(association, Among::Nobody) == BufferedTraffic::Buffered;
                    let the_group_s = tim.group() == BufferedTraffic::Buffered;
                    waits.beacons = waits.beacons.saturating_add(1);
                    waits.with_its_bit = waits.with_its_bit.saturating_add(its.into());
                    waits.with_the_group_s =
                        waits.with_the_group_s.saturating_add(the_group_s.into());
                    until_a_frame = if its {
                        until_a_frame.saturating_add(1)
                    } else {
                        0
                    };
                    waits.longest_until_a_frame = waits.longest_until_a_frame.max(until_a_frame);
                    last = Some(Last {
                        at: record.at,
                        // The next one goes late by less than half of it.
                        until: record.at.saturating_add(interval.mul_f32(1.5)),
                        its,
                        the_group_s,
                    });
                }
                FrameType::Data
                    if !control.retry()
                        && MacHeader::decode(received.frame)
                            .is_some_and(|header| header.control().carries_msdu()) =>
                {
                    let last = last
                        .as_ref()
                        .filter(|last| (last.at..last.until).contains(&record.at));
                    let to_a_group = IndividualAddress::new(addresses.receiver()).is_none();
                    let (went, said) = match addresses.receiver() {
                        receiver if receiver == client => {
                            until_a_frame = 0;
                            (&mut waits.to_it, last.map(|last| last.its))
                        }
                        _ if to_a_group => {
                            (&mut waits.to_the_group, last.map(|last| last.the_group_s))
                        }
                        // Another client's.
                        _ => continue,
                    };
                    went.counts(said, asleep);
                }
                _ => {}
            }
        }
        Ok(waits)
    }
}

/// The Beacon Interval and the TIM of `beacon`.
fn read(beacon: &[u8]) -> Option<(Duration, Tim<'_>)> {
    let interval = BeaconInterval::new(TimeUnits::new(u16::from_le_bytes(
        *beacon.get(INTERVAL..)?.first_chunk()?,
    )))?;
    let tim = Elements::new(beacon.get(ELEMENTS..)?)
        .find(|element| element.id == ElementId::TIM)
        .and_then(|element| Tim::read(element.body))?;
    Some((Duration::from_micros(interval.micros().get()), tim))
}
