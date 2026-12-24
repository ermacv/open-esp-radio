//! Allocation-free HE NDP Announcement parsing and encoding.
//!
//! Received bytes reach this module; nothing here panics on them.
//!
//! This file is outside the build: no `mod` names it
//! (`docs/repository-layout.md`). It returns with a role that sounds.

use crate::frame::FrameControlFields;

use crate::sequence::SequenceNumber;

const NDPA_FRAME_CONTROL: FrameControlFields = FrameControlFields::from_bytes([0x54, 0x00]);
const NDPA_HEADER_SIZE: usize = 17;
const HE_STA_INFO_SIZE: usize = 4;
#[cfg(test)]
const HE_MARKER: u8 = NdpaToken::from_bytes([0]).with_he(true).to_bytes()[0];
const AID11_MASK: u32 = 0x07ff;
const ACTION_NO_ACK_FRAME_CONTROL: FrameControlFields =
    FrameControlFields::from_bytes([0xe0, 0x00]);
const MANAGEMENT_HEADER_SIZE: usize = 24;
const HE_ACTION_CATEGORY: u8 = 30;
const HE_COMPRESSED_BEAMFORMING_AND_CQI_ACTION: u8 = 0;
const HE_MIMO_CONTROL_SIZE: usize = 5;
const REPORT_FIXED_SIZE: usize = MANAGEMENT_HEADER_SIZE + 2 + HE_MIMO_CONTROL_SIZE;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeNdpaError {
    TooShort,
    NotNdpa,
    NotHe,
    MisalignedStationInfo,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeNdpaEncodingError {
    OutputTooShort,
    NoStations,
    DialogTokenOutOfRange,
    ReversedResourceUnitRange,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeCompressedBeamformingReportError {
    TooShort,
    NotActionNoAck,
    NotHeCompressedBeamformingAndCqi,
    MissingAverageSnr,
}

/// One FCS-stripped HE NDP Announcement MPDU.
///
/// SOURCE(esp32s31): complete pinned `libpp[wdev.o]::is_ndpa_to_dut`,
/// size `0x86`. The blob receives an on-air length including the four-byte
/// FCS, takes none of 21 bytes or fewer for its own, subtracts 21 from a longer
/// one, divides by four and walks station words from offset 17. Removing the FCS produces the equivalent checked geometry
/// `(mpdu.len() - 17) / 4`.
/// An HE NDP Announcement: its header's fields and its STA Info fields.
///
/// SOURCE: IEEE Std 802.11ax-2021, 9.3.1.19 (VHT/HE NDP Announcement frame
/// format): Frame Control, Duration, RA, TA, Sounding Dialog Token, then
/// the STA Info fields.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeNdpa<'a> {
    frame_control: FrameControlFields,
    duration: crate::frame::DurationId,
    receiver: [u8; 6],
    transmitter: [u8; 6],
    token: NdpaToken,
    stations: &'a [u8],
}

impl<'a> HeNdpa<'a> {
    pub fn parse(mpdu: &'a [u8]) -> Result<Self, HeNdpaError> {
        let mut reader = oer_portable_values_wire::Reader::new(mpdu);
        let too_short = |_| HeNdpaError::TooShort;
        let frame_control = FrameControlFields::from_bytes(reader.read().map_err(too_short)?);
        let duration = crate::frame::DurationId::from_bytes(reader.read().map_err(too_short)?);
        let receiver = reader.read().map_err(too_short)?;
        let transmitter = reader.read().map_err(too_short)?;
        let token = NdpaToken::from_bytes(reader.read().map_err(too_short)?);
        let stations = reader.remaining();
        if stations.len() < HE_STA_INFO_SIZE {
            return Err(HeNdpaError::TooShort);
        }
        if frame_control.type_and_subtype() != NDPA_FRAME_CONTROL.type_and_subtype() {
            return Err(HeNdpaError::NotNdpa);
        }
        if !token.he() {
            return Err(HeNdpaError::NotHe);
        }
        if !stations.len().is_multiple_of(HE_STA_INFO_SIZE) {
            return Err(HeNdpaError::MisalignedStationInfo);
        }
        Ok(Self {
            frame_control,
            duration,
            receiver,
            transmitter,
            token,
            stations,
        })
    }

    pub const fn frame_control(self) -> FrameControlFields {
        self.frame_control
    }

    pub const fn duration(self) -> crate::frame::DurationId {
        self.duration
    }

    pub const fn receiver_address(self) -> [u8; 6] {
        self.receiver
    }

    pub const fn transmitter_address(self) -> [u8; 6] {
        self.transmitter
    }

    /// Six-bit sounding-dialog token decoded by the complete blob leaf.
    pub const fn dialog_token(self) -> u8 {
        self.token.token()
    }

    pub fn stations(self) -> HeNdpaStationIterator<'a> {
        HeNdpaStationIterator {
            remaining: self.stations,
        }
    }

    /// Reproduce the complete blob's local-AID membership test.
    pub fn contains_association_id(self, association_id: u16) -> bool {
        association_id <= AID11_MASK as u16
            && self
                .stations()
                .any(|station| station.association_id() == association_id)
    }
}

/// One raw four-byte HE NDPA STA Info field.
///
/// Only AID11 is named because it is the only subfield consumed by complete
/// `is_ndpa_to_dut`. The remaining 21 bits stay available as a raw word until
/// an independent blob decoder or the 802.11 specification closes them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeNdpaStationInfo {
    fields: NdpaStationFields,
}

impl HeNdpaStationInfo {
    pub const fn association_id(self) -> u16 {
        self.fields.association_id()
    }

    /// The STA Info field.
    pub const fn fields(self) -> NdpaStationFields {
        self.fields
    }

    pub const fn resource_unit_start_index(self) -> u8 {
        self.fields.resource_unit_start_index()
    }

    pub const fn resource_unit_end_index(self) -> u8 {
        self.fields.resource_unit_end_index()
    }

    pub const fn feedback_type_and_ng_encoding(self) -> u8 {
        self.fields.feedback_type_and_ng_encoding()
    }

    pub const fn disambiguation(self) -> bool {
        self.fields.disambiguation()
    }

    pub const fn codebook_size(self) -> bool {
        self.fields.codebook_size()
    }

    pub const fn nc_encoding(self) -> u8 {
        self.fields.nc_encoding()
    }
}

/// Owned, allocation-free HE NDPA encoder input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeNdpaEncoding<'a> {
    pub duration: crate::frame::Reservation,
    pub receiver_address: [u8; 6],
    pub transmitter_address: [u8; 6],
    pub dialog_token: u8,
    /// The STA Info fields, each set by its own setters.
    ///
    /// SOURCE\[HIL_VENDOR_HE20_NDPA_CBF_2026_07_24]: hardware monitor capture.
    /// Frame 1374 is a complete vendor AP-to-S31 HE20 NDPA. Its STA Info word
    /// `0x0820001d` selects AID 29, RU indices 0..8, feedback/Ng encoding zero,
    /// disambiguation one, codebook zero and Nc zero. Frame 1376, 14.39 us later,
    /// is the S31's HE Compressed Beamforming and CQI Action-No-Ack response.
    pub stations: &'a [NdpaStationFields],
}

impl HeNdpaEncoding<'_> {
    pub const fn encoded_len(self) -> usize {
        NDPA_HEADER_SIZE.saturating_add(self.stations.len().saturating_mul(HE_STA_INFO_SIZE))
    }

    pub fn encode(self, output: &mut [u8]) -> Result<usize, HeNdpaEncodingError> {
        if self.stations.is_empty() {
            return Err(HeNdpaEncodingError::NoStations);
        }
        if self.dialog_token > 0x3f {
            return Err(HeNdpaEncodingError::DialogTokenOutOfRange);
        }
        let length = self.encoded_len();
        if output.len() < length {
            return Err(HeNdpaEncodingError::OutputTooShort);
        }

        let (head, body) = output
            .split_at_mut_checked(NDPA_HEADER_SIZE)
            .ok_or(HeNdpaEncodingError::OutputTooShort)?;
        let header: [&[u8]; 5] = [
            &NDPA_FRAME_CONTROL.to_bytes(),
            &crate::frame::DurationId::reserving(self.duration).to_bytes(),
            &self.receiver_address,
            &self.transmitter_address,
            &[NdpaToken::from_bytes([0])
                .with_he(true)
                .with_token(self.dialog_token)
                .map_err(|_| HeNdpaEncodingError::DialogTokenOutOfRange)?
                .to_bytes()[0]],
        ];
        for (out, byte) in head.iter_mut().zip(header.into_iter().flatten()) {
            *out = *byte;
        }
        let mut writer = oer_portable_values_wire::Writer::new(body);
        for station in self.stations {
            if station.resource_unit_start_index() > station.resource_unit_end_index() {
                return Err(HeNdpaEncodingError::ReversedResourceUnitRange);
            }
            writer
                .write(&station.to_bytes())
                .map_err(|_| HeNdpaEncodingError::OutputTooShort)?;
        }
        Ok(length)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeNdpaStationIterator<'a> {
    remaining: &'a [u8],
}

impl Iterator for HeNdpaStationIterator<'_> {
    type Item = HeNdpaStationInfo;

    fn next(&mut self) -> Option<Self::Item> {
        let mut reader = oer_portable_values_wire::Reader::new(self.remaining);
        let word = reader.array::<HE_STA_INFO_SIZE>().ok()?;
        let rest = reader.remaining();
        self.remaining = rest;
        Some(HeNdpaStationInfo {
            fields: NdpaStationFields::from_bytes(*word),
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.remaining.len() / HE_STA_INFO_SIZE;
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for HeNdpaStationIterator<'_> {}

/// One FCS-stripped HE Compressed Beamforming and CQI Action-No-Ack MPDU.
///
/// SOURCE\[HIL_VENDOR_HE20_NDPA_CBF_2026_07_24]: the same complete vendor
/// sounding exchange as [`HeNdpaStationEncoding`]. Frame 1376 carries HE MIMO
/// Control `0x0dc4008208`, one average-SNR byte and the complete borrowed
/// feedback matrix. This parser deliberately does not interpret matrix angles;
/// it owns only the fixed control word needed to qualify the hardware report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeCompressedBeamformingReport<'a> {
    header: crate::management::ManagementHeader,
    mimo_control: MimoControlFields,
    average_snr: &'a [u8],
    feedback_matrices: &'a [u8],
}

impl<'a> HeCompressedBeamformingReport<'a> {
    const fn control_fields(self) -> MimoControlFields {
        self.mimo_control
    }

    pub fn parse(mpdu: &'a [u8]) -> Result<Self, HeCompressedBeamformingReportError> {
        let mut reader = oer_portable_values_wire::Reader::new(mpdu);
        let fixed = reader
            .array::<REPORT_FIXED_SIZE>()
            .map_err(|_| HeCompressedBeamformingReportError::TooShort)?;
        let rest = reader.remaining();
        let mut reader = oer_portable_values_wire::Reader::new(fixed);
        let header = reader
            .array::<MANAGEMENT_HEADER_SIZE>()
            .map_err(|_| HeCompressedBeamformingReportError::TooShort)?;
        let action = reader.remaining();
        let header = crate::management::ManagementHeader::from_bytes(header);
        if header.frame_control.type_and_subtype() != ACTION_NO_ACK_FRAME_CONTROL.type_and_subtype()
        {
            return Err(HeCompressedBeamformingReportError::NotActionNoAck);
        }
        let mut reader = oer_portable_values_wire::Reader::new(action);
        let &[category, action] = reader
            .array::<2>()
            .map_err(|_| HeCompressedBeamformingReportError::TooShort)?;
        let mimo_control = MimoControlFields::from_bytes(
            reader
                .read()
                .map_err(|_| HeCompressedBeamformingReportError::TooShort)?,
        );
        if category != HE_ACTION_CATEGORY || action != HE_COMPRESSED_BEAMFORMING_AND_CQI_ACTION {
            return Err(HeCompressedBeamformingReportError::NotHeCompressedBeamformingAndCqi);
        }
        let average_snr_len = usize::from(mimo_control.columns()).saturating_add(1);
        let mut reader = oer_portable_values_wire::Reader::new(rest);
        let average_snr = reader
            .take(average_snr_len)
            .map_err(|_| HeCompressedBeamformingReportError::MissingAverageSnr)?;
        let feedback_matrices = reader.remaining();
        Ok(Self {
            header,
            mimo_control,
            average_snr,
            feedback_matrices,
        })
    }

    pub const fn receiver_address(self) -> [u8; 6] {
        self.header.receiver
    }

    pub const fn transmitter_address(self) -> [u8; 6] {
        self.header.transmitter
    }

    pub const fn sequence_number(self) -> SequenceNumber {
        SequenceNumber::from_sequence_control(self.header.sequence_control)
    }

    /// The HE MIMO Control field.
    pub const fn mimo_control(self) -> MimoControlFields {
        self.mimo_control
    }

    pub const fn column_count(self) -> u8 {
        (self.control_fields().columns()).saturating_add(1)
    }

    pub const fn row_count(self) -> u8 {
        (self.control_fields().rows()).saturating_add(1)
    }

    pub const fn bandwidth_encoding(self) -> u8 {
        self.control_fields().bandwidth_encoding()
    }

    pub const fn grouping(self) -> bool {
        self.control_fields().grouping()
    }

    pub const fn codebook_information(self) -> bool {
        self.control_fields().codebook_information()
    }

    pub const fn feedback_type_encoding(self) -> u8 {
        self.control_fields().feedback_type_encoding()
    }

    pub const fn remaining_feedback_segments(self) -> u8 {
        self.control_fields().remaining_feedback_segments()
    }

    pub const fn first_feedback_segment(self) -> bool {
        self.control_fields().first_feedback_segment()
    }

    pub const fn resource_unit_start_index(self) -> u8 {
        self.control_fields().resource_unit_start_index()
    }

    pub const fn resource_unit_end_index(self) -> u8 {
        self.control_fields().resource_unit_end_index()
    }

    pub const fn sounding_dialog_token(self) -> u8 {
        self.control_fields().sounding_dialog_token()
    }

    pub const fn reserved(self) -> u8 {
        self.control_fields().reserved()
    }

    pub fn average_snr(self) -> &'a [u8] {
        self.average_snr
    }

    pub fn feedback_matrices(self) -> &'a [u8] {
        self.feedback_matrices
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11ax-2021, 9.3.1.19 (NDP Announcement frame).
    pub struct NdpaStationFields[4] (little) {
        pub association_id, with_association_id: u16 = 0..11;
        pub resource_unit_start_index, with_resource_unit_start_index: u8 = 11..18;
        pub resource_unit_end_index, with_resource_unit_end_index: u8 = 18..25;
        pub feedback_type_and_ng_encoding, with_feedback_type_and_ng_encoding: u8 = 25..27;
        pub disambiguation, with_disambiguation: bool = 27..28;
        pub codebook_size, with_codebook_size: bool = 28..29;
        pub nc_encoding, with_nc_encoding: u8 = 29..32;
    }
}
oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11ax-2021, 9.3.1.19 (Sounding Dialog Token field).
    pub struct NdpaToken[1] (little) {
        pub he, with_he: bool = 1..2;
        pub token, with_token: u8 = 2..8;
    }
}
oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11ax-2021, 9.4.1.64 (HE MIMO Control field).
    pub struct MimoControlFields[5] (little) {
        pub columns, with_columns: u8 = 0..3;
        pub rows, with_rows: u8 = 3..6;
        pub bandwidth_encoding, with_bandwidth_encoding: u8 = 6..8;
        pub grouping, with_grouping: bool = 8..9;
        pub codebook_information, with_codebook_information: bool = 9..10;
        pub feedback_type_encoding, with_feedback_type_encoding: u8 = 10..12;
        pub remaining_feedback_segments, with_remaining_feedback_segments: u8 = 12..15;
        pub first_feedback_segment, with_first_feedback_segment: bool = 15..16;
        pub resource_unit_start_index, with_resource_unit_start_index: u8 = 16..23;
        pub resource_unit_end_index, with_resource_unit_end_index: u8 = 23..30;
        pub sounding_dialog_token, with_sounding_dialog_token: u8 = 30..36;
        pub reserved, with_reserved: u8 = 36..40;
    }
}

#[cfg(test)]
mod tests;
