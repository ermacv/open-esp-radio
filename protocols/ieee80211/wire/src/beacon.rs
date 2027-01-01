//! An access point's beacon and probe response, each written whole from the
//! facts of its BSS ([`ApBss`]) and what changes from one to the next.
//!
//! Both writers take an array that holds their longest frame, which the
//! build checks, and answer the length they wrote: nothing about a BSS that
//! its types admit is refused here. The caller owns the clock: this codec
//! reads none.

use core::num::NonZeroU8;

use oer_portable_values_bounded::{Index, Length, bits::U8};
use oer_protocols_ieee802_wire::Eui48;

use crate::{
    ap::profile::{Advertisement, ApChannel, LegacyRates},
    channel::Band,
    channel_switch::{
        CHANNEL_SWITCH_ELEMENTS_CAPACITY, ChannelSwitch, EXTENDED_CHANNEL_SWITCHING,
        SupportedOperatingClasses,
    },
    country::{BssCountry, COUNTRY_ELEMENT_CAPACITY},
    element::ElementId,
    encoding::FrameParts,
    extensions::wmm::WMM_PARAMETER_ELEMENT_LEN,
    frame::FrameControlFields,
    he::{HE_NETWORK_ELEMENTS_LEN, HeNetwork},
    ht::{HT_CAPABILITY_IE_LEN, HT_OPERATION_IE_LEN, ht_capability_ie, ht_operation_ie},
    management::{AP_PLACES, AssociationId, MAX_SSID_LEN},
    protection::ApBssProtection,
    security::{BssSecurityElements, OVERRIDING_CAPACITY, RSNE_CAPACITY, RSNXE_CAPACITY},
    sequence::SequenceNumber,
    ssid::Ssid,
    station_beacon::BufferedTraffic,
    tsf::{BeaconInterval, Tbtt, TimestampField, TsfInstant},
};

const MANAGEMENT_HEADER_LEN: usize = 24;
/// The Timestamp, Beacon Interval and Capability Information fields.
const FIXED_FIELDS_LEN: usize = 12;
const FIXED_LEN: usize = MANAGEMENT_HEADER_LEN + FIXED_FIELDS_LEN;

/// The octets of a Partial Virtual Bitmap that names every place of an
/// access point: the identifiers 1 to 256 ([`AssociationId::of_place`]).
const BITMAP_CAPACITY: usize = 256 / 8 + 1;
/// The TIM's fields before its bitmap: DTIM Count, DTIM Period and Bitmap
/// Control.
const TIM_FIELDS_LEN: usize = 3;
const TIM_BODY_CAPACITY: usize = TIM_FIELDS_LEN + BITMAP_CAPACITY;

/// The longest probe response.
pub const AP_PROBE_RESPONSE_CAPACITY: usize = FIXED_LEN
    + 2
    + MAX_SSID_LEN
    + 2
    + LegacyRates::SUPPORTED_LEN as usize
    // The DSSS Parameter Set and ERP elements.
    + 3
    + 3
    + COUNTRY_ELEMENT_CAPACITY
    + CHANNEL_SWITCH_ELEMENTS_CAPACITY
    + SupportedOperatingClasses::CAPACITY
    + RSNE_CAPACITY
    + 2
    + LegacyRates::EXTENDED_LEN as usize
    + WMM_PARAMETER_ELEMENT_LEN
    + HT_CAPABILITY_IE_LEN
    + HT_OPERATION_IE_LEN
    + EXTENDED_CHANNEL_SWITCHING.len()
    + RSNXE_CAPACITY
    + HE_NETWORK_ELEMENTS_LEN
    + OVERRIDING_CAPACITY;

/// The longest beacon: a probe response and the TIM.
pub const AP_BEACON_CAPACITY: usize = AP_PROBE_RESPONSE_CAPACITY + 2 + TIM_BODY_CAPACITY;

/// Beacon, management subtype 8, every flag clear (IEEE Std 802.11-2024,
/// 9.2.4.1.3, Table 9-1).
pub(crate) const BEACON_FRAME_CONTROL: FrameControlFields =
    FrameControlFields::from_bytes([0x80, 0x00]);
/// Probe Response, management subtype 5, every flag clear (the same table).
const PROBE_RESPONSE_FRAME_CONTROL: FrameControlFields =
    FrameControlFields::from_bytes([0x50, 0x00]);

/// Every how many beacons one is a DTIM beacon: 1 to 255 (IEEE Std
/// 802.11-2024, 9.4.2.5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DtimPeriod(NonZeroU8);

impl DtimPeriod {
    /// The period of `beacons`; `None` for zero, which the element reserves.
    pub const fn new(beacons: u8) -> Option<Self> {
        match NonZeroU8::new(beacons) {
            Some(beacons) => Some(Self(beacons)),
            None => None,
        }
    }

    /// The period, in beacons.
    pub const fn get(self) -> u8 {
        self.0.get()
    }

    /// The DTIM Count of the beacon of `tbtt`: the beacons that go before the next DTIM one. The
    /// beacon at the TSF's zero is a DTIM one (IEEE Std 802.11-2024, 11.1.3.2).
    ///
    /// DEPARTURE: the vendor's formula lies one beacon behind it. SOURCE(esp32s31): pinned
    /// `libnet80211.a[ieee80211_hostap.o]::ieee80211_hostap_send_beacon_process` +0x33c..0x386.
    pub fn count_at(self, tbtt: Tbtt) -> DtimCount {
        let place = tbtt.within(self.0);
        DtimCount(match place {
            0 => 0,
            // Below the period.
            place => self.0.get().saturating_sub(place),
        })
    }
}

/// What of an access point's group-addressed frames has not gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupTraffic {
    Nothing,
    /// Frames wait for the next DTIM beacon.
    Waits,
    /// What a DTIM beacon announced has not all gone yet.
    Going,
}

/// The beacons that go before the next DTIM one; zero is that one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DtimCount(u8);

impl DtimCount {
    /// The count.
    pub const fn get(self) -> u8 {
        self.0
    }

    /// The group's bit in the beacon of this count, the Bitmap Control's bit 0. A DTIM beacon
    /// says that frames wait (IEEE Std 802.11-2024, 9.4.2.5), and every beacon that what
    /// the last DTIM one announced has not all gone (11.2.3.6, g)). Frames that came
    /// since are no matter of a beacon between: its bit would wake every sleeper for nothing.
    pub const fn announced(self, group: GroupTraffic) -> BufferedTraffic {
        match (self.0, group) {
            (_, GroupTraffic::Going) | (0, GroupTraffic::Waits) => BufferedTraffic::Buffered,
            (_, GroupTraffic::Waits | GroupTraffic::Nothing) => BufferedTraffic::Clear,
        }
    }

    /// Whether the group's frames go behind the beacon of this count: behind a DTIM one that
    /// announced any.
    pub const fn opens(self, group: GroupTraffic) -> BufferedTraffic {
        match self.0 {
            0 => self.announced(group),
            _ => BufferedTraffic::Clear,
        }
    }
}

/// The places of an access point's clients that frames wait for: the TIM's
/// traffic indication virtual bitmap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApWaiting([u8; BITMAP_CAPACITY]);

impl ApWaiting {
    /// Nobody.
    pub const NONE: Self = Self([0; BITMAP_CAPACITY]);

    /// Frames wait for the client of `place`.
    pub fn mark(&mut self, place: Index<AP_PLACES>) {
        let id = AssociationId::of_place(place).value();
        // A place's identifier is at most 256, so its octet is in the
        // bitmap.
        *Index::<BITMAP_CAPACITY>::clamped(usize::from(id / 8)).slot(&mut self.0) |= 1 << (id % 8);
    }

    /// The octets the element carries, and half of how many octets it leaves out
    /// before them: from the largest even octet N1 before which every bit is
    /// zero to the last octet N2 with a bit set, or one zero octet when
    /// nobody waits (IEEE Std 802.11-2024, 9.4.2.5).
    fn partial(&self) -> (U8<7>, [u8; BITMAP_CAPACITY], Length<BITMAP_CAPACITY>) {
        let marked = || Index::<BITMAP_CAPACITY>::every().filter(|octet| octet.read(&self.0) != 0);
        let first = marked().min().unwrap_or(Index::constant::<0>());
        // Half of the octets left out, which are even: what the Bitmap Offset field holds.
        let offset = U8::<7>::field::<1>(first.to_u8());
        let last = marked().max().unwrap_or(Index::constant::<0>());
        let mut octets = [0; BITMAP_CAPACITY];
        let mut length = Length::ZERO;
        let carried = Index::<BITMAP_CAPACITY>::every()
            .filter(|octet| octet.get() / 2 >= usize::from(offset.get()) && *octet <= last);
        for (to, from) in octets.iter_mut().zip(carried) {
            *to = from.read(&self.0);
            length = length.increment();
        }
        (offset, octets, length)
    }
}

/// What an access point's beacon and probe response say of its BSS.
#[derive(Clone, Copy, Debug)]
pub struct ApBss<'a> {
    pub advertisement: &'a Advertisement,
    /// What it says of its HE; none of a network without it.
    pub he: Option<&'a HeNetwork>,
    /// The access point's address, its BSSID.
    pub access_point: Eui48,
    pub ssid: &'a Ssid,
    pub channel: ApChannel,
    /// Where the network may be.
    pub country: &'a BssCountry,
    pub interval: BeaconInterval,
    pub security: BssSecurityElements,
    /// The ERP and HT Operation elements' protection.
    pub protection: ApBssProtection,
    /// The move of the BSS it announces, its count the beacons left.
    pub switch: Option<ChannelSwitch>,
}

/// The TIM of a beacon that was written without it: where it goes, and what of it the beacon's
/// writer knows. Who holds the frames that wait puts it there, as the beacon is laid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BeaconTim {
    /// The octets before it.
    at: Length<AP_PROBE_RESPONSE_CAPACITY>,
    count: DtimCount,
    period: DtimPeriod,
}

impl BeaconTim {
    /// The beacons before the next DTIM one.
    pub const fn count(&self) -> DtimCount {
        self.count
    }

    /// Put the TIM into `beacon`, whose first `length` octets were written without it: that
    /// frames wait for the clients of `waiting`, and `group` of the group's. The beacon's length
    /// with it; `None`, and nothing changed, when this is no TIM of the beacon's or its place is
    /// too short.
    pub fn put<const N: usize>(
        self,
        beacon: &mut [u8],
        length: Length<N>,
        group: GroupTraffic,
        waiting: &ApWaiting,
    ) -> Option<Length<N>> {
        let (offset, bitmap, octets) = waiting.partial();
        let control = TimBitmapControl::from_bytes([0])
            .with_offset(offset)
            .with_group(self.count.announced(group) == BufferedTraffic::Buffered);
        let [control] = control.to_bytes();
        let fields = [
            ElementId::TIM.value(),
            octets.after::<TIM_FIELDS_LEN, TIM_BODY_CAPACITY>().to_u8(),
            self.count.get(),
            self.period.get(),
            control,
        ];
        let bitmap = octets.prefix(&bitmap);
        let at = self.at.get();
        let tim = fields.len().saturating_add(bitmap.len());
        let whole = Length::new(length.get().saturating_add(tim)).ok()?;
        let place = beacon
            .get_mut(at..whole.get())
            .filter(|_| at <= length.get())?;
        // What lies behind the TIM moves up by its length.
        let rest = place.len().saturating_sub(tim);
        for from in (0..rest).rev() {
            let moved = place.get(from).copied();
            if let (Some(octet), Some(to)) = (moved, place.get_mut(from.saturating_add(tim))) {
                *to = octet;
            }
        }
        let octets = fields.iter().chain(bitmap);
        for (octet, value) in place.iter_mut().zip(octets) {
            *octet = *value;
        }
        Some(whole)
    }
}

impl ApBss<'_> {
    /// The TIM of the beacon that [`Self::write_beacon`] writes, which counts `count` beacons of
    /// `period` to the next DTIM one.
    pub fn tim(&self, period: DtimPeriod, count: DtimCount) -> BeaconTim {
        BeaconTim {
            at: self.before_tim(),
            count,
            period,
        }
    }

    /// Write the beacon but for its TIM ([`BeaconTim::put`]): its length without it. The Timestamp
    /// goes zero: the transmitter writes the TSF there as the beacon goes out (IEEE Std
    /// 802.11-2024, 9.4.1.10). So does the Sequence Number, which whoever lays the beacon writes.
    ///
    /// An array shorter than the longest beacon does not build:
    ///
    /// ```compile_fail,E0080
    /// use oer_protocols_ieee80211_wire::beacon::{AP_BEACON_CAPACITY, ApBss};
    /// use oer_portable_values_bounded::Length;
    /// const SHORT: usize = AP_BEACON_CAPACITY - 1;
    /// fn short(bss: &ApBss<'_>) {
    ///     let _length: Length<SHORT> = bss.write_beacon(&mut [0; SHORT]);
    /// }
    /// # let _built: fn(&ApBss<'_>) = short;
    /// ```
    pub fn write_beacon<const N: usize>(&self, output: &mut [u8; N]) -> Length<N> {
        const {
            if N < AP_BEACON_CAPACITY {
                panic!("the longest beacon fits its array");
            }
        }
        let fixed = self.fixed(
            BEACON_FRAME_CONTROL,
            Eui48::BROADCAST,
            SequenceNumber::ZERO,
            TsfInstant::EPOCH,
        );
        self.write(fixed, output)
    }

    /// The octets of a beacon before its TIM: its fixed part and the elements that go before
    /// ([`Self::write`]).
    fn before_tim(&self) -> Length<AP_PROBE_RESPONSE_CAPACITY> {
        const RATES: usize = 2 + LegacyRates::SUPPORTED_LEN as usize;
        const DSSS: usize = 3;
        let dsss = match self.channel.get().band() {
            Band::Ghz2_4 => DSSS,
            Band::Ghz5 => 0,
        };
        let ssid = self.ssid.length().get();
        Length::clamped(
            const { FIXED_LEN + 2 + RATES }
                .saturating_add(ssid)
                .saturating_add(dsss),
        )
    }

    /// Write the response to a probe of `peer`: the beacon's elements but
    /// its TIM, under the TSF's value `tsf`. Its length.
    pub fn write_probe_response<const N: usize>(
        &self,
        output: &mut [u8; N],
        peer: Eui48,
        sequence: SequenceNumber,
        tsf: TsfInstant,
    ) -> Length<N> {
        const {
            if N < AP_PROBE_RESPONSE_CAPACITY {
                panic!("the longest probe response fits its array");
            }
        }
        self.write(
            self.fixed(PROBE_RESPONSE_FRAME_CONTROL, peer, sequence, tsf),
            output,
        )
    }

    /// The header and the fixed fields.
    fn fixed(
        &self,
        control: FrameControlFields,
        receiver: Eui48,
        sequence: SequenceNumber,
        timestamp: TsfInstant,
    ) -> [u8; FIXED_LEN] {
        let mut fixed = [0; FIXED_LEN];
        let access_point = self.access_point.octets();
        let interval = crate::management::BeaconIntervalField::of(self.interval);
        let capabilities = self
            .advertisement
            .capabilities(self.security.link_protection());
        crate::encoding::write_array::<0, _, _>(&mut fixed, &control.to_bytes());
        crate::encoding::write_array::<4, _, _>(&mut fixed, &receiver.octets());
        crate::encoding::write_array::<10, _, _>(&mut fixed, &access_point);
        crate::encoding::write_array::<16, _, _>(&mut fixed, &access_point);
        crate::encoding::write_array::<22, _, _>(
            &mut fixed,
            &sequence.sequence_control().to_bytes(),
        );
        crate::encoding::write_array::<24, _, _>(
            &mut fixed,
            &TimestampField::of(timestamp).to_bytes(),
        );
        crate::encoding::write_array::<32, _, _>(&mut fixed, &interval.to_bytes());
        crate::encoding::write_array::<34, _, _>(&mut fixed, &capabilities.to_bytes());
        fixed
    }

    /// `fixed`, then every element but a beacon's TIM. The caller checked
    /// that the longest of it fits `output`.
    ///
    /// The elements go in the order of their frame's table, the vendor's own,
    /// WMM's and those of RSN overriding, last. The Secondary Channel Offset is in neither table: it goes
    /// with the Channel Switch Announcement it belongs to.
    ///
    /// An access point of HT, of any width, has operating classes (IEEE Std 802.11-2024, 11.15.3.1),
    /// and says the one that it is in by a Country and a Supported Operating Classes element
    /// (10.22.3). That is the class of the channel the network is on: one that it moves to is said
    /// there. It announces extended channel switches, and its Extended Capabilities say so (11.9.1).
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.3.3.1 (elements go in the order
    /// specified), 9.3.3.2, Table 9-62 (Beacon) and 9.3.3.10, Table 9-69
    /// (Probe Response), which order these elements alike.
    fn write<const N: usize>(&self, fixed: [u8; FIXED_LEN], output: &mut [u8; N]) -> Length<N> {
        let channel = self.channel.get();
        // The 2.4 GHz BSS carries the DSSS Parameter Set and the ERP element;
        // a 5 GHz one carries neither.
        let ghz2_4 = channel.band() == Band::Ghz2_4;
        let dsss = [ElementId::DSSS_PARAMETER_SET.value(), 1, channel.number()];
        let [information] = self.protection.erp_information().to_bytes();
        let erp = [ElementId::ERP.value(), 1, information];
        let switch = self
            .switch
            .map(|switch| (switch.operating_class, switch.elements()));
        let (announcement, extended): (&[u8], &[u8]) = match &switch {
            Some((None, (elements, length))) => (length.prefix(elements), &[]),
            Some((Some(_), (elements, length))) => (&[], length.prefix(elements)),
            None => (&[], &[]),
        };
        FrameParts([
            fixed.as_slice(),
            &[ElementId::SSID.value(), self.ssid.length().to_u8()],
            self.ssid.as_bytes(),
            &[
                ElementId::SUPPORTED_RATES.value(),
                LegacyRates::SUPPORTED_LEN,
            ],
            &self.advertisement.legacy_rates.supported(),
            if ghz2_4 { &dsss } else { &[] },
            // The TIM goes here ([`Self::before_tim`]).
            self.country.as_bytes(),
            announcement,
            if ghz2_4 { &erp } else { &[] },
            &[
                ElementId::EXTENDED_SUPPORTED_RATES.value(),
                LegacyRates::EXTENDED_LEN,
            ],
            &self.advertisement.legacy_rates.extended(),
            self.security.rsne(),
            extended,
            SupportedOperatingClasses::of(channel, self.country.classes()).as_bytes(),
            &ht_capability_ie(self.advertisement.ht, channel),
            &ht_operation_ie(channel, self.protection.ht),
            &EXTENDED_CHANNEL_SWITCHING,
            self.security.rsnxe(),
            self.he.map_or(&[], |he| he.elements()),
            &self.advertisement.wmm.element(),
            self.security.overriding(),
        ])
        .fit(output)
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.5 (TIM element).
    pub struct TimBitmapControl[1] (little) {
        pub group, with_group: bool = 0..1;
        pub offset, with_offset: (u8) = 1..8;
    }
}

#[cfg(test)]
pub(crate) mod tests;
