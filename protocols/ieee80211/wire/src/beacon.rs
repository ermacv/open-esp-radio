//! Bounded, allocation-free AP beacon field ownership.
//!
//! Locate the fixed-size TIM element and derive its DTIM phase from the
//! supplied timestamp and the beacon's advertised interval. The caller owns
//! the clock relation; this codec does not read a backend or executor clock.

use crate::element::ElementId;
use crate::frame::FrameControlFields;
use crate::management::AssociationId;
use oer_protocols_ieee802_wire::Eui48;

use crate::{
    ap::profile::Advertisement,
    channel::{Band, Channel},
    ht::{ht_capability_ie, ht_operation_ie},
    protection::ApBssProtection,
    security::BssSecurityElements,
    sequence::SequenceNumber,
    ssid::Ssid,
};

pub const AP_BEACON_CAPACITY: usize = 256;

const MANAGEMENT_HEADER_LEN: usize = 24;
const BEACON_FIXED_BODY_LEN: usize = 12;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApBeaconBuildError {
    InvalidPrimaryChannel,
    InvalidDtimPeriod,
    /// A 5 GHz BSS advertises a DSSS or HR/DSSS rate (1, 2, 5.5 or
    /// 11 Mbit/s), which that band does not carry.
    DsssRateIn5Ghz,
    OutputTooSmall {
        required: usize,
    },
}

/// Beacon, management subtype 8, every flag clear (IEEE Std 802.11-2020,
/// 9.2.4.1.3, Table 9-1).
const BEACON_FRAME_CONTROL: crate::frame::FrameControlFields =
    crate::frame::FrameControlFields::from_bytes([0x80, 0x00]);

/// Build the exact Open or WPA2-Personal HT/WMM beacon without allocating.
///
/// Open clears Privacy and omits the RSN element. The ERP and HT Operation
/// elements carry `protection`; [`update_bss_protection`] replaces them in
/// place when the peer set changes. The caller owns timestamp/DTIM
/// progression through [`stamp`]; the two-byte TIM bitmap covers the public
/// AID 1..=15 range.
#[expect(
    clippy::too_many_arguments,
    reason = "the frame writer keeps the caller-owned local profile and independent 802.11 fields explicit"
)]
pub fn write_ht_beacon(
    profile: &Advertisement,
    output: &mut [u8],
    access_point: Eui48,
    ssid: &Ssid,
    channel: Channel,
    beacon_interval: crate::tsf::TimeUnits,
    dtim_period: u8,
    management_sequence: SequenceNumber,
    security: BssSecurityElements,
    protection: ApBssProtection,
) -> Result<usize, ApBeaconBuildError> {
    // The 2.4 GHz BSS carries the DSSS Parameter Set and the ERP element;
    // a 5 GHz one carries neither, nor any DSSS rate.
    let ghz2_4 = channel.band() == Band::Ghz2_4;
    if ghz2_4 && !(1..=13).contains(&channel.number()) {
        return Err(ApBeaconBuildError::InvalidPrimaryChannel);
    }
    if !ghz2_4
        && profile
            .legacy_rates
            .supported()
            .iter()
            .chain(profile.legacy_rates.extended())
            .any(|rate| {
                matches!(
                    crate::phy::SupportedRate::from_bytes([*rate]).rate(),
                    2 | 4 | 11 | 22
                )
            })
    {
        return Err(ApBeaconBuildError::DsssRateIn5Ghz);
    }
    if dtim_period == 0 {
        return Err(ApBeaconBuildError::InvalidDtimPeriod);
    }

    let wmm_parameter_ie = profile.wmm.element();
    let ht_capability = ht_capability_ie(profile.ht, channel);
    let ht_operation = ht_operation_ie(channel, protection.ht);
    let (rsn, rsnx) = (security.rsne, security.rsnxe);
    let mut fixed = [0; MANAGEMENT_HEADER_LEN + BEACON_FIXED_BODY_LEN];
    crate::encoding::write_array::<0, _, _>(&mut fixed, &BEACON_FRAME_CONTROL.to_bytes());
    fixed[4..10].fill(0xff);
    crate::encoding::write_array::<10, _, _>(&mut fixed, &access_point.octets());
    crate::encoding::write_array::<16, _, _>(&mut fixed, &access_point.octets());
    crate::encoding::write_array::<22, _, _>(
        &mut fixed,
        &management_sequence.sequence_control().to_bytes(),
    );
    crate::encoding::write_array::<32, _, _>(
        &mut fixed,
        &crate::management::BeaconIntervalField::of(beacon_interval).to_bytes(),
    );
    let capabilities = profile.capabilities(security.link_protection());
    crate::encoding::write_array::<34, _, _>(&mut fixed, &capabilities.to_bytes());
    let dsss = [ElementId::DSSS_PARAMETER_SET.value(), 1, channel.number()];
    let erp = [ElementId::ERP.value(), 1, protection.erp_information()];
    // Bitmap offset zero plus two octets covers AID 1..=15 without aliasing
    // AID 8..=15 onto the first byte. Bit zero of bitmap control remains the
    // independent DTIM multicast indication maintained by `stamp`.
    let tim = [
        ElementId::TIM.value(),
        5,
        dtim_period
            .checked_sub(1)
            .ok_or(ApBeaconBuildError::InvalidDtimPeriod)?,
        dtim_period,
        0,
        0,
        0,
    ];
    crate::encoding::FrameParts([
        fixed.as_slice(),
        &[ElementId::SSID.value(), ssid.length().to_u8()],
        ssid.as_bytes(),
        &[
            ElementId::SUPPORTED_RATES.value(),
            crate::ap::profile::LegacyRates::SUPPORTED_LEN,
        ],
        profile.legacy_rates.supported(),
        if ghz2_4 { &dsss } else { &[] },
        &tim,
        if ghz2_4 { &erp } else { &[] },
        rsn,
        &[
            ElementId::EXTENDED_SUPPORTED_RATES.value(),
            crate::ap::profile::LegacyRates::EXTENDED_LEN,
        ],
        profile.legacy_rates.extended(),
        &wmm_parameter_ie,
        &ht_capability,
        &ht_operation,
        rsnx,
    ])
    .write(output)
    .map_err(|required| ApBeaconBuildError::OutputTooSmall { required })
}

/// Replace the ERP Information and HT Operation protection fields of one
/// beacon or probe-response template in place.
///
/// Every other byte, including the TIM that [`write_tim`]
/// resizes, is retained. A 2.4 GHz template (one with a DSSS Parameter Set)
/// needs both elements, a 5 GHz one the HT Operation; a template without
/// them is rejected unchanged.
pub fn update_bss_protection(
    frame: &mut [u8],
    protection: ApBssProtection,
) -> Result<(), ApBeaconProtectionError> {
    const FIXED_BEACON_LENGTH: usize = MANAGEMENT_HEADER_LEN + BEACON_FIXED_BODY_LEN;
    let mut erp = None;
    let mut ht_operation = None;
    let mut dsss = false;
    let mut reader = oer_portable_wire::Reader::new(frame);
    reader
        .array::<FIXED_BEACON_LENGTH>()
        .map_err(|_| ApBeaconProtectionError::MalformedElement)?;
    while !reader.is_empty() {
        let [id, length] = reader
            .read::<2>()
            .map_err(|_| ApBeaconProtectionError::MalformedElement)?;
        let value = frame
            .len()
            .checked_sub(reader.remaining().len())
            .ok_or(ApBeaconProtectionError::MalformedElement)?;
        reader
            .take(usize::from(length))
            .map_err(|_| ApBeaconProtectionError::MalformedElement)?;
        match ElementId::new(id) {
            ElementId::ERP if length == 1 => erp = Some(value),
            ElementId::DSSS_PARAMETER_SET => dsss = true,
            ElementId::HT_OPERATION if length == 22 => {
                ht_operation = Some(
                    value
                        .checked_add(2)
                        .ok_or(ApBeaconProtectionError::MalformedElement)?,
                )
            }
            _ => {}
        }
    }
    let Some(ht_operation) = ht_operation else {
        return Err(ApBeaconProtectionError::MissingProtectionElement);
    };
    if dsss && erp.is_none() {
        return Err(ApBeaconProtectionError::MissingProtectionElement);
    }
    if let Some(erp) = erp {
        *frame
            .get_mut(erp)
            .ok_or(ApBeaconProtectionError::MalformedElement)? = protection.erp_information();
    }
    *frame
        .get_mut(ht_operation)
        .ok_or(ApBeaconProtectionError::MalformedElement)? = protection.ht.information_byte();
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApBeaconProtectionError {
    MalformedElement,
    MissingProtectionElement,
}

/// Why an edit of a written beacon template failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BeaconTemplateError {
    /// The template's elements do not parse, or it carries no TIM.
    Malformed,
    /// The template's storage cannot hold the edit.
    Full,
}

/// Insert `elements` right after the TIM element of the `len`-byte beacon
/// template in `template`, moving the later elements up; returns the new
/// length.
///
/// SOURCE: IEEE Std 802.11-2020, 9.3.3.2, Table 9-34 (Beacon frame body:
/// the Channel Switch Announcement and later elements follow the TIM).
pub fn insert_after_tim(
    template: &mut [u8],
    len: usize,
    elements: &[u8],
) -> Result<usize, BeaconTemplateError> {
    let (tim, _, _) = dtim(template.get(..len).ok_or(BeaconTemplateError::Malformed)?)
        .ok_or(BeaconTemplateError::Malformed)?;
    let &[_, tim_length] = template
        .get(tim..)
        .and_then(|bytes| bytes.first_chunk::<2>())
        .ok_or(BeaconTemplateError::Malformed)?;
    let at = tim
        .checked_add(2)
        .and_then(|offset| offset.checked_add(usize::from(tim_length)))
        .ok_or(BeaconTemplateError::Malformed)?;
    let end = len
        .checked_add(elements.len())
        .filter(|end| *end <= template.len())
        .ok_or(BeaconTemplateError::Full)?;
    if at > len {
        return Err(BeaconTemplateError::Malformed);
    }
    for source in (at..len).rev() {
        let destination = source
            .checked_add(elements.len())
            .ok_or(BeaconTemplateError::Full)?;
        let byte = *template.get(source).ok_or(BeaconTemplateError::Malformed)?;
        *template
            .get_mut(destination)
            .ok_or(BeaconTemplateError::Full)? = byte;
    }
    for (destination, byte) in template.iter_mut().skip(at).zip(elements) {
        *destination = *byte;
    }
    Ok(end)
}

/// Remove every element whose ID is one of `ids` from the element list of
/// the `len`-byte beacon template, zeroing the freed tail; returns the new
/// length.
pub fn remove_elements(
    template: &mut [u8],
    len: usize,
    ids: &[ElementId],
) -> Result<usize, BeaconTemplateError> {
    const FIXED_BEACON_LENGTH: usize = MANAGEMENT_HEADER_LEN + BEACON_FIXED_BODY_LEN;
    let mut len = len;
    let mut offset = FIXED_BEACON_LENGTH;
    while let Some([id, length]) = template
        .get(offset..len)
        .and_then(|bytes| bytes.first_chunk::<2>())
        .copied()
    {
        let length = usize::from(length)
            .checked_add(2)
            .ok_or(BeaconTemplateError::Malformed)?;
        let end = offset
            .checked_add(length)
            .filter(|end| *end <= len)
            .ok_or(BeaconTemplateError::Malformed)?;
        if ids.contains(&ElementId::new(id)) {
            for (destination, source) in (offset..len).zip(end..len) {
                let byte = *template.get(source).ok_or(BeaconTemplateError::Malformed)?;
                *template
                    .get_mut(destination)
                    .ok_or(BeaconTemplateError::Malformed)? = byte;
            }
            let previous = len;
            len = len
                .checked_sub(length)
                .ok_or(BeaconTemplateError::Malformed)?;
            template
                .get_mut(len..previous)
                .ok_or(BeaconTemplateError::Malformed)?
                .fill(0);
        } else {
            offset = end;
        }
    }
    Ok(len)
}

/// Write `count` into the Channel Switch Count of the `len`-byte beacon
/// template's Channel Switch Announcement or Extended Channel Switch
/// Announcement; `None` when the template carries neither.
///
/// SOURCE: IEEE Std 802.11-2020, 9.4.2.18 (Channel Switch Announcement
/// element: Mode, New Channel Number, Count) and 9.4.2.52 (Extended Channel
/// Switch Announcement element: Mode, New Operating Class, New Channel
/// Number, Count).
pub fn write_channel_switch_count(template: &mut [u8], len: usize, count: u8) -> Option<()> {
    const FIXED_BEACON_LENGTH: usize = MANAGEMENT_HEADER_LEN + BEACON_FIXED_BODY_LEN;
    let mut remaining = template.get_mut(FIXED_BEACON_LENGTH..len)?;
    while let Some(([id, length], rest)) = remaining.split_first_chunk_mut::<2>() {
        let (body, tail) = rest.split_at_mut_checked(usize::from(*length))?;
        if matches!(
            (ElementId::new(*id), *length),
            (ElementId::CHANNEL_SWITCH_ANNOUNCEMENT, 3)
                | (ElementId::EXTENDED_CHANNEL_SWITCH_ANNOUNCEMENT, 4)
        ) {
            *body.last_mut()? = count;
            return Some(());
        }
        remaining = tail;
    }
    None
}

/// Locate the TIM element in one bounded AP beacon.
///
/// The strict profile qualifies management objects up to 1600 bytes. Expanding
/// the maximum element count keeps this parser finite without a data-dependent
/// control-flow cycle in either the submit or TX-done root.
#[expect(
    unused_assignments,
    reason = "the unrolled element walk assigns the reader after its last element too"
)]
pub fn dtim(bytes: &[u8]) -> Option<(usize, u8, u8)> {
    const FIXED_BEACON_LENGTH: usize = 24 + 8 + 2 + 2;

    let mut reader = oer_portable_wire::Reader::new(bytes);
    let fixed = reader.array::<FIXED_BEACON_LENGTH>().ok()?;
    if FrameControlFields::from_bytes([fixed[0], fixed[1]]).type_and_subtype() != 32 {
        return None;
    }
    let mut offset = FIXED_BEACON_LENGTH;
    macro_rules! inspect_element {
        () => {{
            let mut reader = oer_portable_wire::Reader::new(bytes.get(offset..)?);
            let [id, length] = reader.read::<2>().ok()?;
            let element = reader.take(usize::from(length)).ok()?;
            if ElementId::new(id) == ElementId::TIM {
                let [count, period, _, _] =
                    oer_portable_wire::Reader::new(element).read::<4>().ok()?;
                return (period != 0 && count < period).then_some((offset, count, period));
            }
            offset = offset.checked_add(2)?.checked_add(usize::from(length))?;
        }};
    }

    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    inspect_element!();
    None
}

/// Write the TIM's Partial Virtual Bitmap: a bit for each identifier of
/// `waiting`, the clients an access point holds individually addressed frames
/// for. Every following information element keeps its octets.
///
/// The bitmap is the standard's canonical one (IEEE Std 802.11-2020,
/// 9.4.2.5): from the largest even octet N1 before which every bit is zero to
/// the last octet N2 with a bit set, or one zero octet when nobody waits.
///
/// The length of the frame, which grows or shrinks with the bitmap. Capacity
/// and the present TIM are checked before the frame is moved, so `None`
/// leaves `storage` unchanged.
pub fn write_tim(
    storage: &mut [u8],
    frame_len: usize,
    waiting: impl Iterator<Item = AssociationId> + Clone,
) -> Option<usize> {
    let frame = storage.get(..frame_len)?;
    let (tim_offset, _, _) = dtim(frame)?;
    let current_body_len = usize::from(*frame.get(tim_offset.checked_add(1)?)?);
    if current_body_len < 4 {
        return None;
    }
    let current_end = tim_offset.checked_add(2_usize.checked_add(current_body_len)?)?;
    if current_end > frame_len {
        return None;
    }
    let octet = |id: AssociationId| id.value() / 8;
    // N1 is even; an identifier's octet is at most 250.
    let first = waiting.clone().map(octet).min().unwrap_or(0) & !1;
    let last = waiting.clone().map(octet).max().unwrap_or(0);
    let octets = usize::from(last.checked_sub(first)?).checked_add(1)?;
    let desired_body_len = 3_usize.checked_add(octets)?;
    let desired_body_len_u8 = u8::try_from(desired_body_len).ok()?;
    let new_len = frame_len
        .checked_sub(current_body_len)?
        .checked_add(desired_body_len)?;
    if new_len > storage.len() {
        return None;
    }

    let bitmap_at = tim_offset.checked_add(5)?;
    let desired_end = bitmap_at.checked_add(octets)?;
    if desired_end != current_end {
        crate::encoding::move_within(storage, current_end..frame_len, desired_end).ok()?;
    }

    *storage.get_mut(tim_offset.checked_add(1)?)? = desired_body_len_u8;
    let control = storage.get_mut(tim_offset.checked_add(4)?)?;
    let group = TimBitmapControl::from_bytes([*control]).group();
    *control = TimBitmapControl::from_bytes([u8::try_from(first).ok()?])
        .with_group(group)
        .to_bytes()[0];
    let bitmap = storage.get_mut(bitmap_at..desired_end)?;
    bitmap.fill(0);
    for id in waiting {
        let at = usize::from(octet(id).checked_sub(first)?);
        *bitmap.get_mut(at)? |= 1 << (id.value() % 8);
    }
    if new_len < frame_len {
        storage.get_mut(new_len..frame_len)?.fill(0);
    }
    Some(new_len)
}

/// Write the DTIM count and the group-traffic indication of the beacon due
/// at the access point's TSF value `tsf`, and zero into its Timestamp field
/// (IEEE Std 802.11-2020 9.4.1.10): the transmitter writes the TSF there as
/// the beacon goes out. The DTIM count and its group indication, the beacon
/// that carries them, and `(count, period)`.
pub fn stamp(
    bytes: &mut [u8],
    tsf: crate::tsf::TsfInstant,
    group: crate::station_beacon::BufferedTraffic,
) -> Option<(u8, u8)> {
    const FIXED_BEACON_LENGTH: usize = 24 + 8 + 2 + 2;
    if bytes.len() < FIXED_BEACON_LENGTH {
        return None;
    }
    oer_portable_wire::Writer::new(bytes.get_mut(24..32)?)
        .write(&crate::tsf::TimestampField::of(crate::tsf::TsfInstant::EPOCH).to_bytes())
        .ok()?;
    let (tim_offset, _, period) = dtim(bytes)?;
    let interval = crate::management::BeaconIntervalField::from_bytes(
        *oer_portable_wire::Reader::new(bytes.get(32..)?)
            .array::<2>()
            .ok()?,
    )
    .interval()
    .span::<crate::tsf::Ieee80211Tsf>();
    let phase = u8::try_from(
        tsf.as_micros()
            .checked_div(interval.as_micros())?
            .checked_rem(u64::from(period))?,
    )
    .ok()?;
    let count = period.checked_sub(1)?.checked_sub(phase)?;
    *bytes.get_mut(tim_offset.checked_add(2)?)? = count;

    // IEEE 802.11 TIM bitmap-control bit 0 announces buffered group traffic
    // only in a DTIM beacon. The queue itself remains Rust-owned and is
    // released by the corresponding TX-done edge.
    let bitmap_control = bytes.get_mut(tim_offset.checked_add(4)?)?;
    *bitmap_control = TimBitmapControl::from_bytes([*bitmap_control])
        .with_group(count == 0 && group == crate::station_beacon::BufferedTraffic::Buffered)
        .to_bytes()[0];
    Some((count, period))
}

oer_portable_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2020, 9.4.2.5 (TIM element).
    pub struct TimBitmapControl[1] (little) {
        pub group, with_group: bool = 0..1;
        pub offset, with_offset: u8 = 1..8;
    }
}

#[cfg(test)]
mod tests;
