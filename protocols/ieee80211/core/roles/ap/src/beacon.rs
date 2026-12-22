//! The beacon's template in its place, and the frame made of it at a TBTT.
//!
//! The template is written where it stays ([`ApBeacon::write`]). At each
//! publication it takes the frame's sequence number, the TIM and the DTIM
//! count of the access point's TSF. The Timestamp field goes zero: the
//! transmitter writes the TSF there as the beacon goes out. When a beacon is
//! due is its owner's schedule ([`crate::tbtt`]).
//!
//! A move of the BSS to another channel is announced in the template: the
//! Channel Switch Announcement (and, for a 40 MHz channel, the Secondary
//! Channel Offset) follows the TIM, and each publication writes the beacons
//! left until the switch. After the beacon that counts one the switch is
//! due at the next TBTT; the template is then written again for the new
//! channel.

use oer_portable_bounded::Length;
use oer_portable_time::{Duration, Instant};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::{
    ap::profile::Advertisement,
    beacon::{
        AP_BEACON_CAPACITY, ApBeaconBuildError, BeaconTemplateError, insert_after_tim,
        remove_elements, stamp, write_channel_switch_count, write_ht_beacon, write_tim,
    },
    channel::Channel,
    channel_switch::ChannelSwitch,
    element::ElementId,
    frame::write_sequence_control,
    management::AssociationId,
    protection::ApBssProtection,
    sequence::SequenceNumber,
    ssid::Ssid,
    station_beacon::BufferedTraffic,
    tsf::{TimeUnits, TsfInstant},
};

use crate::security_policy::ApSecurityPolicy;

/// What a beacon's template says of its BSS.
#[derive(Clone, Copy, Debug)]
pub struct ApBeaconTemplate<'a> {
    pub advertisement: &'a Advertisement,
    /// The access point's address, its BSSID.
    pub access_point: Eui48,
    pub ssid: &'a Ssid,
    pub channel: Channel,
    pub interval: TimeUnits,
    pub dtim_period: u8,
    pub security: ApSecurityPolicy,
}

/// The beacon's template, in its place.
pub struct ApBeacon {
    storage: [u8; AP_BEACON_CAPACITY],
    len: Length<AP_BEACON_CAPACITY>,
    interval: Duration,
    /// The announced move of the BSS: its count is the beacons left until
    /// the switch, zero once it is due.
    channel_switch: Option<ChannelSwitch>,
}

/// One beacon to transmit.
#[derive(Debug)]
pub struct ApBeaconFrame<'a> {
    /// The frame, from its header on.
    pub bytes: &'a [u8],
    /// Whether it is a DTIM beacon that announces group traffic: the group's
    /// frames go after it.
    pub group: BufferedTraffic,
}

/// Why a channel switch cannot be announced.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApChannelSwitchError {
    /// An announcement counts at least one beacon: the access point's
    /// stations learn of the move before it happens.
    ZeroCount,
    /// The template has no TIM to place the announcement after.
    MalformedTemplate,
    /// The template's storage cannot hold the announcement.
    Full,
}

const fn template_error(error: BeaconTemplateError) -> ApChannelSwitchError {
    match error {
        BeaconTemplateError::Malformed => ApChannelSwitchError::MalformedTemplate,
        BeaconTemplateError::Full => ApChannelSwitchError::Full,
    }
}

impl ApBeacon {
    /// A place without a template: it makes no beacon.
    pub const fn blank() -> Self {
        Self {
            storage: [0; AP_BEACON_CAPACITY],
            len: Length::ZERO,
            interval: Duration::ZERO,
            channel_switch: None,
        }
    }

    /// Write the template of `template` in place of the last one, without
    /// an announcement.
    ///
    /// # Errors
    ///
    /// It does not fit or a value is out of range: the place holds no
    /// template.
    pub fn write(&mut self, template: &ApBeaconTemplate<'_>) -> Result<(), ApBeaconBuildError> {
        self.len = Length::ZERO;
        self.channel_switch = None;
        let written = write_ht_beacon(
            template.advertisement,
            &mut self.storage,
            template.access_point,
            template.ssid,
            template.channel,
            template.interval,
            template.dtim_period,
            SequenceNumber::ZERO,
            template.security.advertisement(),
            ApBssProtection::default(),
        )?;
        self.len = Length::new(written)
            .map_err(|_| ApBeaconBuildError::OutputTooSmall { required: written })?;
        self.interval = template.interval.span::<oer_portable_time::Monotonic>();
        Ok(())
    }

    /// The template, which a probe response repeats without its TIM.
    pub fn advertisement(&self) -> &[u8] {
        self.len.prefix(&self.storage)
    }

    /// The beacon interval.
    pub const fn interval(&self) -> Duration {
        self.interval
    }

    /// Announce `switch` in every beacon from the next one on, in place of
    /// an earlier announcement: its count is the beacons left, the first of
    /// them included.
    pub fn announce_channel_switch(
        &mut self,
        switch: ChannelSwitch,
    ) -> Result<(), ApChannelSwitchError> {
        if switch.count == 0 {
            return Err(ApChannelSwitchError::ZeroCount);
        }
        let mut elements = [0_u8; 8];
        let added = switch
            .encode_elements(&mut elements)
            .ok_or(ApChannelSwitchError::Full)?;
        let length = |octets| Length::new(octets).map_err(|_| ApChannelSwitchError::Full);
        self.len = length(
            remove_elements(
                &mut self.storage,
                self.len.get(),
                &[
                    ElementId::CHANNEL_SWITCH_ANNOUNCEMENT,
                    ElementId::EXTENDED_CHANNEL_SWITCH_ANNOUNCEMENT,
                    ElementId::SECONDARY_CHANNEL_OFFSET,
                ],
            )
            .map_err(template_error)?,
        )?;
        let elements = elements.get(..added).ok_or(ApChannelSwitchError::Full)?;
        self.len = length(
            insert_after_tim(&mut self.storage, self.len.get(), elements)
                .map_err(template_error)?,
        )?;
        self.channel_switch = Some(switch);
        Ok(())
    }

    /// The announced move, its count the beacons left until it.
    pub const fn channel_switch(&self) -> Option<ChannelSwitch> {
        self.channel_switch
    }

    /// The announced move, once the beacon that counted one was made: the
    /// switch happens at the next TBTT, before the next beacon.
    pub fn channel_switch_due(&self) -> Option<ChannelSwitch> {
        self.channel_switch.filter(|switch| switch.count == 0)
    }

    /// Make the beacon of the TSF's value `tsf`: its sequence number, its
    /// DTIM count, `waiting` in its TIM and `group` in it when it is a DTIM
    /// beacon.
    ///
    /// `None` without a template, and while an announced switch is due: no
    /// beacon goes out on the old channel after the one that counted one.
    pub fn frame(
        &mut self,
        tsf: Instant,
        sequence: SequenceNumber,
        waiting: impl Iterator<Item = AssociationId> + Clone,
        group: BufferedTraffic,
    ) -> Option<ApBeaconFrame<'_>> {
        if self.channel_switch_due().is_some() {
            return None;
        }
        let (dtim_count, _) = stamp(
            self.len.prefix_mut(&mut self.storage),
            // The caller's TSF counts its epoch's microseconds on the
            // image's monotonic clock: the same microseconds.
            TsfInstant::from_micros(tsf.as_micros()),
            group,
        )?;
        write_sequence_control(&mut self.storage, sequence.sequence_control())?;
        let len = write_tim(&mut self.storage, self.len.get(), waiting)?;
        self.len = Length::new(len).ok()?;
        if let Some(switch) = &mut self.channel_switch {
            write_channel_switch_count(&mut self.storage, len, switch.count)?;
            switch.count = switch.count.checked_sub(1)?;
        }
        Some(ApBeaconFrame {
            bytes: self.len.prefix(&self.storage),
            group: if dtim_count == 0 {
                group
            } else {
                BufferedTraffic::Clear
            },
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
