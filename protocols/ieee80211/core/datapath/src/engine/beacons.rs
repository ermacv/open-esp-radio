//! What an access point sends of itself: its beacons, each at its target time, and the answers to
//! those who look for a network.
//!
//! Both are written from the facts of the BSS, which its start gave ([`BssFacts`]) and which lie in
//! their place until its end: nothing of them is copied. The time of a beacon is a number, counted
//! from the TSF's zero ([`Tbtt`]), and its DTIM's count comes of that number and of no clock's
//! reading: one that is written late says what it would have said.
//!
//! The TIM is said as the beacon is written: for whom a frame waits is the engine's to know. Behind a
//! DTIM beacon that announced them the group's frames go, once it went.

use core::num::NonZeroU8;

use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, FrameRoom, ManagementTxPlan, ReceivePort, TsfIs,
};
use oer_protocols_ieee80211_core_upper_mac::protection::{BasicRates, BssProtection};
use oer_protocols_ieee80211_wire::ap::profile::{Advertisement, ApChannel};
use oer_protocols_ieee80211_wire::beacon::{
    AP_BEACON_CAPACITY, ApBss, ApWaiting, DtimPeriod, GroupTraffic,
};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::protection::ApBssProtection;
use oer_protocols_ieee80211_wire::security::BssSecurityElements;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, Tbtt, TsfInstant};

use super::EnginePort;
use super::access_point::BssRoom;
use super::given::{Class, Goes};
use super::part::{Data, Part};
use crate::own::{BEACON_LINE, Fate, GivenLines, PROBE_LINE};

/// What a BSS says of itself in its beacons and to those who look for a network.
#[derive(Clone, Copy, Debug)]
pub struct BssSays {
    pub advertisement: Advertisement,
    pub ssid: Ssid,
    pub channel: ApChannel,
    pub interval: BeaconInterval,
    /// Every how many beacons one is a DTIM beacon.
    pub dtim: DtimPeriod,
    pub security: BssSecurityElements,
    /// How long a Probe Response may wait for the air: who asked listens no longer.
    pub answers: Duration,
}

/// When `tbtt` is, by beacons of `interval` and a TSF that began at `zero`: past the end of time,
/// never.
fn instant(tbtt: Tbtt, zero: Instant, interval: BeaconInterval) -> Option<Instant> {
    zero.checked_add(Duration::from_micros(tbtt.at(interval)?.as_micros()))
}

/// The value at `now` of a TSF that began at `zero`.
const fn tsf(zero: Instant, now: Instant) -> TsfInstant {
    TsfInstant::from_micros(now.saturating_duration_since(zero).as_micros())
}

/// Who waits for a Probe Response, one at a time: another request is dropped, and its sender asks
/// again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Looks {
    Nobody,
    /// This station, and its answer is not written yet.
    For(IndividualAddress),
}

/// A BSS that runs.
pub(super) struct Bss<K: 'static> {
    pub(super) facts: BssRoom<K>,
    /// What its members ask of every transmitter.
    pub(super) protection: ApBssProtection,
    /// The next beacon is that of this time.
    next: Tbtt,
    /// Whether the group's frames go behind the beacon that is on its way.
    opens: BufferedTraffic,
    looks: Looks,
}

/// What a pass over the beacons leaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub(super) enum Beat {
    /// A beacon that announced the group's frames went: they go now.
    Opens,
    Goes,
}

impl<K> Bss<K> {
    pub(super) fn new(facts: BssRoom<K>) -> Self {
        Self {
            facts,
            protection: ApBssProtection::default(),
            next: Tbtt::FIRST,
            opens: BufferedTraffic::Clear,
            looks: Looks::Nobody,
        }
    }

    /// What its members ask of every transmitter, as its own frames go by it.
    pub(super) fn asks(&self) -> BssProtection {
        let says = &self.facts.says;
        let rates = &says.advertisement.legacy_rates;
        let security = says.security.link_protection();
        BssProtection {
            erp: self.protection.erp,
            ht: self.protection.ht.mode,
            basic_rates: BasicRates::from_rate_elements(rates.supported(), rates.extended()),
            short_preamble: says.advertisement.capabilities(security).short_preamble(),
            ..BssProtection::UNPROTECTED
        }
    }

    /// When the next beacon is due, of a TSF that is so.
    pub(super) fn deadline(&self, tsf: TsfIs) -> Option<Instant> {
        match tsf {
            TsfIs::Running(zero) => instant(self.next, zero, self.facts.says.interval),
            TsfIs::Stopped => None,
        }
    }

    /// `address` looks for the network `ssid`, or for any.
    pub(super) fn looked_for(&mut self, address: IndividualAddress, ssid: &[u8]) {
        let ours =
            oer_protocols_ieee80211_wire::ap::probe::matches_ssid(&self.facts.says.ssid, ssid);
        if ours && self.looks == Looks::Nobody {
            self.looks = Looks::For(address);
        }
    }
}

#[cfg(test)]
impl<K> Bss<K> {
    /// Its state, for the search that merges equal states.
    pub(super) fn key(&self) -> std::string::String {
        std::format!("{:?} {:?} {:?}", self.next, self.opens, self.looks)
    }
}

/// What the BSS of `says` and `protection` says of itself at `access_point`.
fn bss_of(
    says: &BssSays,
    access_point: IndividualAddress,
    protection: ApBssProtection,
) -> ApBss<'_> {
    ApBss {
        advertisement: &says.advertisement,
        access_point: access_point.get(),
        ssid: &says.ssid,
        channel: says.channel,
        interval: says.interval,
        security: says.security,
        protection,
        switch: None,
    }
}

impl<
    'r,
    'id: 'r,
    P,
    const CLIENTS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Part<'r, 'id, P, AccessPoint, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>
where
    P: ReceivePort<'id>,
{
    /// Do for `bss` what is due at `now`: read what the last beacon and the last answer came to, and
    /// write the next ones. `waits` says for which clients a frame waits, and `group` what of the
    /// group's has not gone.
    ///
    /// Longest run: a beacon and a Probe Response written.
    pub(super) fn beats<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        bss: &mut Bss<P::Caps>,
        (waits, group): (
            impl Fn(&Self, &P) -> ApWaiting,
            impl Fn(&Self, &P) -> GroupTraffic,
        ),
        now: Instant,
    ) -> Beat
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        // A beacon that waited past its time leaves the port first, and the next one has its block.
        self.look(port, now);
        let mut beat = Beat::Goes;
        if let Some((_, _, fate)) = self.given.at(BEACON_LINE).ended() {
            self.given.at_mut(BEACON_LINE).read();
            if core::mem::replace(&mut bss.opens, BufferedTraffic::Clear)
                == BufferedTraffic::Buffered
                && !matches!(fate, Fate::Unsent)
            {
                beat = Beat::Opens;
            }
        }
        if self.given.at(PROBE_LINE).ended().is_some() {
            self.given.at_mut(PROBE_LINE).read();
        }
        let TsfIs::Running(zero) = self.clock.is() else {
            return beat;
        };
        if self.data != Data::Flowing {
            return beat;
        }
        let interval = bss.facts.says.interval;
        let due = instant(bss.next, zero, interval).is_some_and(|due| due <= now);
        if due {
            // One that is late is that of the last time, and those between are never made up for.
            let tbtt = Tbtt::last(interval, tsf(zero, now)).max(bss.next);
            bss.next = tbtt.next();
            if self.given.at(BEACON_LINE).is_empty() {
                let (waiting, group) = (waits(self, port), group(self, port));
                self.beacon(port, bss, tbtt, (&waiting, group), (zero, now));
            }
        }
        if let Looks::For(address) = bss.looks
            && self.given.at(PROBE_LINE).is_empty()
        {
            bss.looks = Looks::Nobody;
            self.answers(port, bss, address, now);
        }
        beat
    }

    /// Write the beacon of `tbtt`. Without a block, or on a channel that does not carry its rate,
    /// none goes: the next one says what it would have said.
    fn beacon<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        bss: &mut Bss<P::Caps>,
        tbtt: Tbtt,
        (waiting, group): (&ApWaiting, GroupTraffic),
        (zero, now): (Instant, Instant),
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        const {
            if BYTES < AP_BEACON_CAPACITY {
                panic!("the longest beacon fits a buffer");
            }
        }
        let says = &bss.facts.says;
        let frame = bss_of(says, self.own, bss.protection);
        let tim = frame.tim(says.dtim, says.dtim.count_at(tbtt));
        let Some(until) = instant(tbtt.next(), zero, says.interval) else {
            return;
        };
        let written = |octets: &mut [u8]| {
            let place = octets.first_chunk_mut::<AP_BEACON_CAPACITY>()?;
            let length = frame.write_beacon(place);
            tim.put(place, length, group, waiting)
        };
        let laid = self.lies(port, (Class::Beacon, NonZeroU8::MIN, until), written, now);
        if laid == Laid::Lies {
            bss.opens = tim.count().opens(group);
        }
    }

    /// Answer `address`, which looked for the network, once: who hears nothing asks again.
    fn answers<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        bss: &Bss<P::Caps>,
        address: IndividualAddress,
        now: Instant,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        let says = &bss.facts.says;
        let frame = bss_of(says, self.own, bss.protection);
        let until = now.saturating_add(says.answers);
        let written = |octets: &mut [u8]| {
            let place = octets.first_chunk_mut::<AP_BEACON_CAPACITY>()?;
            // The hardware writes the TSF as the frame goes out.
            let (number, timestamp) = (SequenceNumber::ZERO, TsfInstant::EPOCH);
            Some(frame.write_probe_response(place, address.get(), number, timestamp))
        };
        let _: Laid = self.lies(port, (Class::Answer, NonZeroU8::MIN, until), written, now);
    }

    /// Lay the frame that `write` writes in a block of the port's, in its line.
    fn lies<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        (class, attempts, until): (Class, NonZeroU8, Instant),
        write: impl FnOnce(&mut [u8]) -> Option<Length<AP_BEACON_CAPACITY>>,
        now: Instant,
    ) -> Laid
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        let Ok(mut block) = port.lend_block() else {
            return Laid::Nothing;
        };
        let Some(length) = write(block.octets()) else {
            port.block_unused(block);
            return Laid::Nothing;
        };
        let at = match class {
            Class::Beacon => BEACON_LINE,
            Class::Answer | Class::Given(_) => PROBE_LINE,
        };
        let goes = Goes {
            class,
            sealed: FrameProtection::Unprotected,
            plan: ManagementTxPlan::new(self.plane.bss().own.rate(), attempts),
            until,
        };
        match self.lay(
            port,
            (block, Length::clamped(length.get())),
            goes,
            (at, None),
            now,
        ) {
            Ok(()) => Laid::Lies,
            Err((_, block)) => {
                port.block_unused(block);
                Laid::Nothing
            }
        }
    }
}

/// Whether a frame was laid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Laid {
    Lies,
    Nothing,
}
