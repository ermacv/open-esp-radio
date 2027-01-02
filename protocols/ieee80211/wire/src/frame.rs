//! Checked management/data frame geometry shared by transmit and receive.
//!
//! Received bytes reach this module; nothing here panics on them.

use crate::qos::Tid;
use crate::sequence::SequenceControl;
use crate::station_beacon::BufferedTraffic;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::{Length, bits::U16};
use oer_protocols_ieee802_wire::Eui48;

/// The Frame Control field of a data or management frame of protocol
/// version 0: never a control frame, whose kinds have their own buffers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameControl(FrameControlFields);

/// The Protected Frame subfield of a Frame Control field: the frame body
/// is encapsulated by a cryptographic protocol, or not (IEEE Std
/// 802.11-2024, 9.2.4.1.9).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameProtection {
    Protected,
    Unprotected,
}

/// The Retry subfield of a Frame Control field: the frame is a
/// retransmission of an earlier frame, or its first transmission (IEEE Std
/// 802.11-2024, 9.2.4.1.6).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Retry {
    First,
    Retransmission,
}

impl FrameControl {
    /// The field's subfields.
    pub const fn fields(self) -> FrameControlFields {
        self.0
    }
    /// `field`, when it is a data or management frame of version 0.
    pub const fn new(fields: FrameControlFields) -> Option<Self> {
        if fields.version() == 0 && matches!(fields.kind(), FrameType::Data | FrameType::Management)
        {
            Some(Self(fields))
        } else {
            None
        }
    }

    /// Select the Protected Frame subfield while retaining the validated
    /// frame kind.
    pub const fn with_protected(self, protection: FrameProtection) -> Self {
        Self::of_fields(
            self.fields()
                .with_protected(matches!(protection, FrameProtection::Protected)),
        )
    }
    /// Select the Retry subfield without changing the frame's kind,
    /// protection or direction.
    pub const fn with_retry(self, retry: Retry) -> Self {
        Self::of_fields(
            self.fields()
                .with_retry(matches!(retry, Retry::Retransmission)),
        )
    }

    /// The field of `fields`, which keep a validated frame kind.
    const fn of_fields(fields: FrameControlFields) -> Self {
        Self(fields)
    }
    /// This MPDU repeats an earlier transmission.
    pub const fn retry(self) -> bool {
        self.fields().retry()
    }
    /// A data frame.
    pub const fn is_data(self) -> bool {
        matches!(self.fields().kind(), FrameType::Data)
    }
    /// A management frame.
    pub const fn is_management_frame(self) -> bool {
        matches!(self.fields().kind(), FrameType::Management)
    }
    /// Payload has CCMP protection.
    pub const fn protected(self) -> bool {
        self.fields().protected()
    }
    /// The station is in power save mode from this frame on.
    pub const fn power_management(self) -> bool {
        self.fields().power_management()
    }
    /// Whether the sender has more for the receiver, or for the group, behind this frame.
    pub const fn more_data(self) -> BufferedTraffic {
        match self.fields().more_data() {
            true => BufferedTraffic::Buffered,
            false => BufferedTraffic::Clear,
        }
    }
    /// The DS direction bits, ToDS followed by FromDS.
    pub const fn ds(self) -> u16 {
        self.fields().ds()
    }
    /// The subtype of a management frame; a frame of another kind reads its
    /// subtype bits as one.
    pub const fn management_subtype(self) -> ManagementSubtype {
        self.fields().management_subtype()
    }
    /// The subtype of a control frame; a frame of another kind reads its
    /// subtype bits as one.
    pub const fn control_subtype(self) -> ControlSubtype {
        self.fields().control_subtype()
    }
    /// The subtype of a data frame; a frame of another kind reads its
    /// subtype bits as one.
    pub const fn data_subtype(self) -> DataSubtype {
        self.fields().data_subtype()
    }
    /// Another fragment follows.
    pub const fn more_fragments(self) -> bool {
        self.fields().more_fragments()
    }

    pub const fn is_action_no_ack(self) -> bool {
        self.fields().type_and_subtype() == 0b11_1000
    }

    /// A data frame whose body is an MSDU behind its LLC/SNAP header, or an A-MSDU: Data, and
    /// QoS Data with any of its CF bits. A Null has no body; an EBCS Data frame's (subtype 1) is
    /// not laid out so, and the rest are reserved or have none.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.2.4.1.3, Table 9-1.
    pub const fn carries_msdu(self) -> bool {
        self.is_data()
            && matches!(
                self.data_subtype(),
                DataSubtype::Data
                    | DataSubtype::QosData
                    | DataSubtype::QosDataCfAck
                    | DataSubtype::QosDataCfPoll
                    | DataSubtype::QosDataCfAckCfPoll
            )
    }

    pub const fn is_qos_data(self) -> bool {
        matches!(self.fields().kind(), FrameType::Data) && self.fields().qos()
    }

    pub const fn is_four_address(self) -> bool {
        matches!(self.fields().kind(), FrameType::Data) && self.fields().ds() == 3
    }

    /// Whether the frame carries an HT Control field: the Order bit of a
    /// QoS data or management frame; in a non-QoS data frame the bit
    /// requests strictly ordered service instead.
    pub const fn has_ht_control(self) -> bool {
        self.fields().order()
            && (self.is_qos_data() || matches!(self.fields().kind(), FrameType::Management))
    }
}

/// The address fields of a protocol-version-0 MPDU, present as its type,
/// subtype and DS bits define them:
///
/// - management: Addresses 1 to 3 and Sequence Control;
/// - data: the same, and Address 4 when both To DS and From DS are set;
/// - control: Address 1, and Address 2 for the subtypes that carry a TA
///   ([`ControlLayout`]).
///
/// Every field the frame's type holds must be complete; a captured prefix
/// that ends inside one is refused, not read as a shorter frame. A frame
/// whose address layout this view does not know (a TACK, a Control Frame
/// Extension, a reserved control subtype or an extension frame) is refused
/// as such, never read as Address 1 alone.
///
/// SOURCE: IEEE Std 802.11-2024, 9.2.3 (General frame format, Figure 9-2),
/// 9.3.2.1 (Data frame format: Address 4 with To DS and From DS set), 9.3.3.1
/// (Management frame format) and 9.3.1 (Control frames).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AddressFields {
    control: FrameControlFields,
    receiver: Eui48,
    rest: AfterReceiver,
}

/// The fields after Address 1, as the frame's layout holds them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AfterReceiver {
    /// A control frame of Address 1 alone: CTS, Ack, Control Wrapper.
    Nothing,
    /// A control frame that carries a TA.
    Transmitter(Eui48),
    /// A management frame, or a data frame without Address 4: Addresses 2
    /// and 3 and Sequence Control.
    Three {
        transmitter: Eui48,
        address3: Eui48,
        sequence_control: SequenceControl,
    },
    /// A data frame with both To DS and From DS set: Address 4 as well.
    Four {
        transmitter: Eui48,
        address3: Eui48,
        sequence_control: SequenceControl,
        address4: Eui48,
    },
}

/// Why a frame's address fields cannot be read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddressFieldsError {
    /// The frame ends inside a field its type holds.
    Truncated,
    /// A protocol version other than 0, whose layout is not defined here.
    UnknownVersion,
    /// A frame type or control subtype whose address layout this view does
    /// not know.
    UnknownLayout,
}

/// The layout Frame Control decides, before any field it governs is read.
#[derive(Clone, Copy)]
enum AddressLayout {
    Receiver,
    Transmitter,
    Three,
    Four,
}

impl AddressFields {
    /// The address fields of `frame`.
    pub fn parse(frame: &[u8]) -> Result<Self, AddressFieldsError> {
        let mut reader = oer_portable_values_wire::Reader::new(frame);
        let truncated = |_| AddressFieldsError::Truncated;
        let control = FrameControlFields::from_bytes(reader.read().map_err(truncated)?);
        if control.version() != 0 {
            return Err(AddressFieldsError::UnknownVersion);
        }
        // Frame Control alone decides the layout, before any field it
        // governs is read: an unknown layout is refused as such, however
        // short the frame.
        let layout = match control.kind() {
            FrameType::Management => AddressLayout::Three,
            FrameType::Data if control.to_ds() && control.from_ds() => AddressLayout::Four,
            FrameType::Data => AddressLayout::Three,
            FrameType::Control => match control_layout(control.control_subtype()) {
                ControlLayout::ReceiverAndTransmitter => AddressLayout::Transmitter,
                ControlLayout::Receiver => AddressLayout::Receiver,
                ControlLayout::Unknown => return Err(AddressFieldsError::UnknownLayout),
            },
            FrameType::Extension => return Err(AddressFieldsError::UnknownLayout),
        };
        let _duration: [u8; 2] = reader.read().map_err(truncated)?;
        let receiver = Eui48::read(&mut reader).map_err(truncated)?;
        // A struct expression evaluates its fields in the order written: the
        // order of the fields in the frame.
        let rest = match layout {
            AddressLayout::Receiver => AfterReceiver::Nothing,
            AddressLayout::Transmitter => {
                AfterReceiver::Transmitter(Eui48::read(&mut reader).map_err(truncated)?)
            }
            AddressLayout::Three => AfterReceiver::Three {
                transmitter: Eui48::read(&mut reader).map_err(truncated)?,
                address3: Eui48::read(&mut reader).map_err(truncated)?,
                sequence_control: SequenceControl::from_bytes(reader.read().map_err(truncated)?),
            },
            AddressLayout::Four => AfterReceiver::Four {
                transmitter: Eui48::read(&mut reader).map_err(truncated)?,
                address3: Eui48::read(&mut reader).map_err(truncated)?,
                sequence_control: SequenceControl::from_bytes(reader.read().map_err(truncated)?),
                address4: Eui48::read(&mut reader).map_err(truncated)?,
            },
        };
        Ok(Self {
            control,
            receiver,
            rest,
        })
    }

    pub const fn control(&self) -> FrameControlFields {
        self.control
    }

    /// Address 1.
    pub const fn receiver(&self) -> Eui48 {
        self.receiver
    }

    /// The fields after Address 1.
    pub const fn rest(&self) -> AfterReceiver {
        self.rest
    }

    /// Address 2, in management and data frames and in a control frame
    /// carrying a TA.
    pub const fn transmitter(&self) -> Option<Eui48> {
        match self.rest {
            AfterReceiver::Nothing => None,
            AfterReceiver::Transmitter(transmitter)
            | AfterReceiver::Three { transmitter, .. }
            | AfterReceiver::Four { transmitter, .. } => Some(transmitter),
        }
    }

    /// Address 3, in management and data frames.
    pub const fn address3(&self) -> Option<Eui48> {
        match self.rest {
            AfterReceiver::Nothing | AfterReceiver::Transmitter(_) => None,
            AfterReceiver::Three { address3, .. } | AfterReceiver::Four { address3, .. } => {
                Some(address3)
            }
        }
    }

    /// Sequence Control, in management and data frames.
    pub const fn sequence_control(&self) -> Option<SequenceControl> {
        match self.rest {
            AfterReceiver::Nothing | AfterReceiver::Transmitter(_) => None,
            AfterReceiver::Three {
                sequence_control, ..
            }
            | AfterReceiver::Four {
                sequence_control, ..
            } => Some(sequence_control),
        }
    }

    /// Address 4, in a data frame with both To DS and From DS set.
    pub const fn address4(&self) -> Option<Eui48> {
        match self.rest {
            AfterReceiver::Four { address4, .. } => Some(address4),
            _ => None,
        }
    }

    /// Every address the frame holds, in field order.
    pub fn addresses(&self) -> impl Iterator<Item = Eui48> {
        [
            Some(self.receiver),
            self.transmitter(),
            self.address3(),
            self.address4(),
        ]
        .into_iter()
        .flatten()
    }
}

/// The addresses a control frame of one subtype carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlLayout {
    /// The RA alone.
    Receiver,
    /// The RA, then the TA.
    ReceiverAndTransmitter,
    /// A layout this codec does not interpret.
    Unknown,
}

/// The addresses a control frame of `subtype` carries.
///
/// SOURCE: IEEE Std 802.11-2024, 9.3.1 (Control frames): RTS, PS-Poll,
/// CF-End, BlockAckReq, BlockAck, VHT NDP Announcement and Beamforming
/// Report Poll carry RA and TA; CTS and Ack carry RA alone; Control Wrapper
/// carries Address 1, then the carried frame's fields. IEEE Std
/// 802.11-2024, 9.3.1 (Trigger frame format): RA and TA. TACK and the
/// Control Frame Extension subtypes are not interpreted here.
pub const fn control_layout(subtype: ControlSubtype) -> ControlLayout {
    match subtype {
        ControlSubtype::Trigger
        | ControlSubtype::BeamformingReportPoll
        | ControlSubtype::VhtNdpAnnouncement
        | ControlSubtype::BlockAckRequest
        | ControlSubtype::BlockAck
        | ControlSubtype::PsPoll
        | ControlSubtype::Rts
        | ControlSubtype::CfEnd
        | ControlSubtype::CfEndCfAck => ControlLayout::ReceiverAndTransmitter,
        ControlSubtype::Cts | ControlSubtype::Ack | ControlSubtype::ControlWrapper => {
            ControlLayout::Receiver
        }
        ControlSubtype::Tack
        | ControlSubtype::ControlFrameExtension
        | ControlSubtype::Reserved(_) => ControlLayout::Unknown,
    }
}

/// To DS and From DS of a data frame, with Address 4 exactly when both
/// are set.
///
/// SOURCE: IEEE Std 802.11-2024, 9.2.4.1.4 (To DS and From DS subfields,
/// Table 9-3) and 9.3.2.1 (Data frame format: Address 4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DataDirection {
    /// Neither bit: a frame within an IBSS or a direct link.
    Neither,
    /// To DS alone: a frame to the AP.
    ToDs,
    /// From DS alone: a frame from the AP.
    FromDs,
    /// Both bits: a mesh or WDS frame, with its Address 4.
    Wds(Eui48),
}

/// What a data or management header holds after Sequence Control, as its
/// type decides it. The Frame Control bits it decides are not stored
/// beside it: [`MacHeader::control`] derives them from the variant.
///
/// SOURCE: IEEE Std 802.11-2024, 9.2.3 (General frame format), 9.3.2.1
/// (Data frame format) and 9.3.3.1 (Management frame format); the Order
/// bit, 9.2.4.1.10: an HT Control field in a QoS data or management frame,
/// the StrictlyOrdered service class in a non-QoS data frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeaderLayout {
    /// A management frame: HT Control when its Order bit is set.
    Management { ht_control: Option<[u8; 4]> },
    /// A non-QoS data frame: no QoS Control and no HT Control. Its Order
    /// bit, the StrictlyOrdered class, stays among the frame's other bits.
    Data { direction: DataDirection },
    /// A QoS data frame: QoS Control, and HT Control when its Order bit is
    /// set.
    QosData {
        direction: DataDirection,
        qos: QosControl,
        ht_control: Option<[u8; 4]>,
    },
}

/// A complete MAC header with its checked variable-length boundary.
#[derive(Clone, Copy, Debug)]
pub struct DecodedHeader<'a> {
    header: MacHeader,
    frame: &'a [u8],
    body: &'a [u8],
}
impl<'a> DecodedHeader<'a> {
    /// Decode the complete MAC/QoS/HT-Control header.
    pub fn decode(frame: &'a [u8]) -> Option<Self> {
        let mut reader = oer_portable_values_wire::Reader::new(frame);
        let control = FrameControl::new(FrameControlFields::from_bytes(reader.read().ok()?))?;
        let fields = control.fields();
        let duration = DurationId::from_bytes(reader.read().ok()?);
        let address1 = Eui48::read(&mut reader).ok()?;
        let address2 = Eui48::read(&mut reader).ok()?;
        let address3 = Eui48::read(&mut reader).ok()?;
        let sequence_control = SequenceControl::from_bytes(reader.read().ok()?);
        let direction =
            |reader: &mut oer_portable_values_wire::Reader<'a>| -> Option<DataDirection> {
                Some(match (fields.to_ds_bit(), fields.from_ds_bit()) {
                    (false, false) => DataDirection::Neither,
                    (true, false) => DataDirection::ToDs,
                    (false, true) => DataDirection::FromDs,
                    (true, true) => DataDirection::Wds(Eui48::read(reader).ok()?),
                })
            };
        let ht = |reader: &mut oer_portable_values_wire::Reader<'a>| -> Option<Option<[u8; 4]>> {
            if fields.order() {
                Some(Some(reader.read().ok()?))
            } else {
                Some(None)
            }
        };
        // Address 4, then QoS Control, then HT Control: the fields' order.
        let layout = if control.is_management_frame() {
            HeaderLayout::Management {
                ht_control: ht(&mut reader)?,
            }
        } else if fields.qos() {
            let direction = direction(&mut reader)?;
            let qos = QosControl::from_bytes(reader.read().ok()?);
            HeaderLayout::QosData {
                direction,
                qos,
                ht_control: ht(&mut reader)?,
            }
        } else {
            HeaderLayout::Data {
                direction: direction(&mut reader)?,
            }
        };
        Some(Self {
            header: MacHeader {
                others: MacHeader::others_of(fields, &layout),
                duration,
                address1,
                address2,
                address3,
                sequence_control,
                layout,
            },
            frame,
            body: reader.remaining(),
        })
    }
    /// The decoded header.
    pub const fn header(&self) -> MacHeader {
        self.header
    }
    /// The decoded `control` field.
    pub const fn control(&self) -> FrameControl {
        self.header.control()
    }
    /// The decoded `duration` field.
    pub const fn duration(&self) -> DurationId {
        self.header.duration
    }
    /// The decoded `receiver` field.
    pub const fn receiver(&self) -> Eui48 {
        self.header.address1
    }
    /// The decoded `transmitter` field.
    pub const fn transmitter(&self) -> Eui48 {
        self.header.address2
    }
    /// The decoded `address3` field.
    pub const fn address3(&self) -> Eui48 {
        self.header.address3
    }
    /// The decoded `sequence_control` field.
    pub const fn sequence_control(&self) -> SequenceControl {
        self.header.sequence_control
    }
    /// The decoded `address4` field.
    pub const fn address4(&self) -> Option<Eui48> {
        self.header.address4()
    }
    /// The decoded `qos` field.
    pub const fn qos(&self) -> Option<QosControl> {
        self.header.qos()
    }
    /// The decoded `ht_control` field.
    pub const fn ht_control(&self) -> Option<[u8; 4]> {
        self.header.ht_control()
    }
    /// The complete MPDU whose header was decoded.
    pub const fn frame(&self) -> &'a [u8] {
        self.frame
    }
    /// Bytes following all MAC header fields.
    pub const fn body(&self) -> &'a [u8] {
        self.body
    }
}

/// The Ack Policy a lower-MAC frame writes into its QoS Control field.
/// SOURCE: IEEE Std 802.11-2024, 9.2.4.5.4 (Ack Policy subfield), Table
/// 9-13: Normal Ack or Implicit BAR is 0, No Ack is 1.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QosAckPolicy {
    /// The addressed receiver acknowledges this frame.
    Normal,
    /// No acknowledgement is solicited.
    NoAck,
}

impl QosAckPolicy {
    /// The two-bit subfield.
    pub const fn field(self) -> oer_portable_values_bounded::bits::U8<2> {
        match self {
            Self::Normal => oer_portable_values_bounded::bits::U8::constant::<0>(),
            Self::NoAck => oer_portable_values_bounded::bits::U8::constant::<1>(),
        }
    }
}

impl QosControl {
    /// Whether its receiver answers it with a BlockAck alone, when it is asked for one: the frame is
    /// of a block ack agreement.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.2.4.5.4 (Ack Policy Indicator subfield): Block Ack is 3.
    pub const fn is_under_block_ack(self) -> bool {
        self.ack_policy().get() == 3
    }
}

/// The octets of a data or management header: at most those of a QoS Data header of four
/// addresses with its HT Control (IEEE Std 802.11-2024, 9.2.3).
pub type MacHeaderLength = Length<36>;

/// A data or management MAC header. Its layout ([`HeaderLayout`]) is a
/// sum by the frame's type, and the Frame Control bits the layout decides
/// are derived from it, so a header whose Frame Control disagrees with its
/// fields cannot be built.
///
/// SOURCE: IEEE Std 802.11-2024, 9.3.2.1 (Data frame format) and 9.3.3.1
/// (Management frame format): Frame Control, Duration/ID, Address 1 to
/// Address 3, Sequence Control, Address 4, QoS Control and HT Control in
/// transmission order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacHeader {
    /// Frame Control without the bits the layout decides: the type, the
    /// QoS subtype bit, a data frame's To DS and From DS, and the Order bit
    /// of a management or QoS data frame are clear here.
    others: FrameControlFields,
    duration: DurationId,
    address1: Eui48,
    address2: Eui48,
    address3: Eui48,
    sequence_control: SequenceControl,
    layout: HeaderLayout,
}

impl MacHeader {
    /// A data header in `direction` between `address1`, its receiver, and
    /// `address2`, its transmitter, with `qos` on a QoS one: Address 3, the
    /// Duration and the Sequence Control zero, no other bit set.
    pub(crate) const fn data(
        direction: DataDirection,
        address1: Eui48,
        address2: Eui48,
        qos: Option<QosControl>,
    ) -> Self {
        Self {
            others: FrameControlFields::from_bytes([0; 2]),
            duration: DurationId::from_bytes([0; 2]),
            address1,
            address2,
            address3: Eui48::ZERO,
            sequence_control: SequenceControl::from_bytes([0; 2]),
            layout: match qos {
                None => HeaderLayout::Data { direction },
                Some(qos) => HeaderLayout::QosData {
                    direction,
                    qos,
                    ht_control: None,
                },
            },
        }
    }

    /// Decode the header at the start of `frame`.
    pub fn decode(frame: &[u8]) -> Option<Self> {
        DecodedHeader::decode(frame).map(|decoded| decoded.header)
    }

    /// `fields` without the bits `layout` decides.
    const fn others_of(fields: FrameControlFields, layout: &HeaderLayout) -> FrameControlFields {
        // A management frame's bit B7 is a bit of its subtype, and its DS
        // bits are its own: only a data frame's are the layout's.
        let fields = fields.with_type_data(false);
        match layout {
            HeaderLayout::Management { .. } => fields.with_order(false),
            HeaderLayout::Data { .. } => fields
                .with_qos(false)
                .with_to_ds_bit(false)
                .with_from_ds_bit(false),
            HeaderLayout::QosData { .. } => fields
                .with_qos(false)
                .with_to_ds_bit(false)
                .with_from_ds_bit(false)
                .with_order(false),
        }
    }

    /// The Frame Control field: the header's other bits and those its
    /// layout decides.
    pub const fn control(&self) -> FrameControl {
        const fn directed(
            fields: FrameControlFields,
            direction: DataDirection,
        ) -> FrameControlFields {
            let (to_ds, from_ds) = match direction {
                DataDirection::Neither => (false, false),
                DataDirection::ToDs => (true, false),
                DataDirection::FromDs => (false, true),
                DataDirection::Wds(_) => (true, true),
            };
            fields
                .with_type_data(true)
                .with_to_ds_bit(to_ds)
                .with_from_ds_bit(from_ds)
        }
        FrameControl::of_fields(match self.layout {
            HeaderLayout::Management { ht_control } => self.others.with_order(ht_control.is_some()),
            HeaderLayout::Data { direction } => directed(self.others, direction),
            HeaderLayout::QosData {
                direction,
                ht_control,
                ..
            } => directed(self.others, direction)
                .with_qos(true)
                .with_order(ht_control.is_some()),
        })
    }
    /// The fields after Sequence Control.
    pub const fn layout(&self) -> HeaderLayout {
        self.layout
    }
    /// The Duration/ID field.
    pub const fn duration(&self) -> DurationId {
        self.duration
    }
    /// Address 1, the receiver.
    pub const fn address1(&self) -> Eui48 {
        self.address1
    }
    /// Address 2, the transmitter.
    pub const fn address2(&self) -> Eui48 {
        self.address2
    }
    /// Address 3.
    pub const fn address3(&self) -> Eui48 {
        self.address3
    }
    /// The Sequence Control field.
    pub const fn sequence_control(&self) -> SequenceControl {
        self.sequence_control
    }
    /// Address 4 of a four-address data frame.
    pub const fn address4(&self) -> Option<Eui48> {
        match self.layout {
            HeaderLayout::Data {
                direction: DataDirection::Wds(address4),
            }
            | HeaderLayout::QosData {
                direction: DataDirection::Wds(address4),
                ..
            } => Some(address4),
            _ => None,
        }
    }
    /// The QoS Control field of a QoS data frame.
    pub const fn qos(&self) -> Option<QosControl> {
        match self.layout {
            HeaderLayout::QosData { qos, .. } => Some(qos),
            _ => None,
        }
    }
    /// The HT Control field.
    pub const fn ht_control(&self) -> Option<[u8; 4]> {
        match self.layout {
            HeaderLayout::Management { ht_control } | HeaderLayout::QosData { ht_control, .. } => {
                ht_control
            }
            HeaderLayout::Data { .. } => None,
        }
    }

    /// The same header with the Protected Frame subfield `protection`.
    pub const fn with_protected(self, protection: FrameProtection) -> Self {
        Self {
            others: self
                .others
                .with_protected(matches!(protection, FrameProtection::Protected)),
            ..self
        }
    }
    /// The same header with Address 1 `address1`.
    pub const fn with_address1(self, address1: Eui48) -> Self {
        Self { address1, ..self }
    }
    /// The same header with Address 3 `address3`.
    pub const fn with_address3(self, address3: Eui48) -> Self {
        Self { address3, ..self }
    }
    /// The same header with the Sequence Control field `sequence_control`.
    pub const fn with_sequence_control(self, sequence_control: SequenceControl) -> Self {
        Self {
            sequence_control,
            ..self
        }
    }
    /// The same header with its QoS Control changed by `change`; a header
    /// without one, which has nothing to change, as it is.
    pub fn map_qos(self, change: impl FnOnce(QosControl) -> QosControl) -> Self {
        match self.layout {
            HeaderLayout::QosData {
                direction,
                qos,
                ht_control,
            } => Self {
                layout: HeaderLayout::QosData {
                    direction,
                    qos: change(qos),
                    ht_control,
                },
                ..self
            },
            HeaderLayout::Management { .. } | HeaderLayout::Data { .. } => self,
        }
    }

    /// The header's length in octets: 24 for Frame Control, Duration/ID,
    /// three addresses and Sequence Control, then 6 for Address 4, 2 for
    /// QoS Control and 4 for HT Control.
    pub const fn header_len(&self) -> MacHeaderLength {
        match self.layout {
            HeaderLayout::Management { ht_control: None } => MacHeaderLength::constant::<24>(),
            HeaderLayout::Management {
                ht_control: Some(_),
            } => MacHeaderLength::constant::<28>(),
            HeaderLayout::Data {
                direction: DataDirection::Wds(_),
            } => MacHeaderLength::constant::<30>(),
            HeaderLayout::Data { .. } => MacHeaderLength::constant::<24>(),
            HeaderLayout::QosData {
                direction,
                ht_control,
                ..
            } => match (
                matches!(direction, DataDirection::Wds(_)),
                ht_control.is_some(),
            ) {
                (false, false) => MacHeaderLength::constant::<26>(),
                (false, true) => MacHeaderLength::constant::<30>(),
                (true, false) => MacHeaderLength::constant::<32>(),
                (true, true) => MacHeaderLength::constant::<36>(),
            },
        }
    }

    /// The header's octets in transmission order (IEEE Std 802.11-2024,
    /// 9.2.3: Frame Control, Duration/ID, Address 1 to 3, Sequence Control,
    /// Address 4, QoS Control, HT Control), [`Self::header_len`] of them.
    pub fn octets(&self) -> impl Iterator<Item = u8> + use<> {
        self.control()
            .fields()
            .to_bytes()
            .into_iter()
            .chain(self.duration.to_bytes())
            .chain(self.address1.octets())
            .chain(self.address2.octets())
            .chain(self.address3.octets())
            .chain(self.sequence_control.to_bytes())
            .chain(self.address4().into_iter().flat_map(Eui48::octets))
            .chain(self.qos().map(QosControl::to_bytes).into_iter().flatten())
            .chain(self.ht_control().into_iter().flatten())
    }

    /// Write the header at the start of `out` and return its length. A
    /// shorter `out` is refused before any octet is written.
    pub fn encode(
        &self,
        out: &mut [u8],
    ) -> Result<MacHeaderLength, oer_portable_values_wire::Error> {
        let len = self.header_len();
        let Some(header) = out.get_mut(..len.get()) else {
            return Err(oer_portable_values_wire::Error::Truncated {
                required: len.get(),
                remaining: out.len(),
            });
        };
        for (place, octet) in header.iter_mut().zip(self.octets()) {
            *place = octet;
        }
        Ok(len)
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.2.4.1 (Frame Control field).
    pub struct FrameControlFields[2] (little) {
        pub version, with_version: u8 = 0..2;
        pub kind, with_kind: (FrameType) = 2..4;
        pub subtype, with_subtype: u16 = 4..8;
        pub management_subtype, with_management_subtype: [ManagementSubtype] = 4..8, view;
        pub control_subtype, with_control_subtype: [ControlSubtype] = 4..8, view;
        pub data_subtype, with_data_subtype: [DataSubtype] = 4..8, view;
        pub type_and_subtype, with_type_and_subtype: u8 = 2..8, view;
        /// Type bit B3: set in a data (10) or extension (11) frame, clear
        /// in a management (00) or control (01) one.
        /// SOURCE: IEEE Std 802.11-2024, 9.2.4.1.3 (Type and Subtype
        /// subfields).
        pub type_data, with_type_data: bool = 3..4, view;
        /// Data subtype bit B6: the frame carries no Frame Body (Null and
        /// CF-only subtypes).
        /// SOURCE: IEEE Std 802.11-2024, 9.2.4.1.3 (Type and Subtype
        /// subfields).
        pub no_data, with_no_data: bool = 6..7, view;
        /// Data subtype bits B4 and B5: CF-Ack and CF-Poll.
        /// SOURCE: IEEE Std 802.11-2024, 9.2.4.1.3 (Type and Subtype
        /// subfields).
        pub cf_ack, with_cf_ack: bool = 4..5, view;
        pub cf_poll, with_cf_poll: bool = 5..6, view;
        pub qos, with_qos: bool = 7..8, view;
        pub ds, with_ds: u16 = 8..10;
        /// SOURCE: IEEE Std 802.11-2024, 9.2.4.1.4 (To DS and From DS
        /// subfields).
        pub to_ds_bit, with_to_ds_bit: bool = 8..9, view;
        pub from_ds_bit, with_from_ds_bit: bool = 9..10, view;
        pub more_fragments, with_more_fragments: bool = 10..11;
        pub retry, with_retry: bool = 11..12;
        pub power_management, with_power_management: bool = 12..13;
        pub more_data, with_more_data: bool = 13..14;
        pub protected, with_protected: bool = 14..15;
        pub order, with_order: bool = 15..16;
    }
}
oer_portable_values_wire::bitfield! {
    /// The Duration/ID field: a duration in microseconds, or, in a PS-Poll,
    /// the AID; its meaning is the frame's.
    /// SOURCE: IEEE Std 802.11-2024, 9.2.4.2 (Duration/ID field, Table
    /// 9-9).
    pub struct DurationId[2] (little) {
        micros, with_micros: (u16) = 0..15;
        identifier, with_identifier: bool = 15..16;
    }
}

impl DurationId {
    /// The field that says `reservation`.
    pub const fn reserving(reservation: Reservation) -> Self {
        Self::from_bytes([0; 2]).with_micros(reservation.0)
    }

    /// For how long the frame reserves the medium; `None` when the field has its high bit, which no
    /// duration has.
    pub const fn reservation(self) -> Option<Reservation> {
        if self.identifier() {
            return None;
        }
        Some(Reservation(self.micros()))
    }
}

/// For how long a frame reserves the medium behind itself: 0 to 32 767 microseconds.
///
/// SOURCE: IEEE Std 802.11-2024, 9.2.4.2 (Duration/ID field, Table 9-9).
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Reservation(U16<15>);

impl Reservation {
    /// None.
    pub const NONE: Self = Self(U16::ZERO);
    /// The longest.
    pub const MAX: Self = Self(U16::constant::<32_767>());

    /// Of `span`, whole microseconds; `None` when the field has no room for it.
    pub const fn new(span: Duration) -> Option<Self> {
        let micros = span.as_micros();
        if micros > Self::MAX.0.get() as u64 {
            return None;
        }
        Some(Self(U16::field_u64::<0>(micros)))
    }

    /// Its length.
    pub const fn duration(self) -> Duration {
        Duration::from_micros(self.0.get() as u64)
    }
}
oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.2.4.5 (QoS Control field).
    pub struct QosControl[2] (little) {
        pub tid, with_tid: (Tid) = 0..4;
        pub eosp, with_eosp: bool = 4..5;
        pub ack_policy, with_ack_policy: (u8) = 5..7;
        pub amsdu, with_amsdu: bool = 7..8;
        upper, with_upper: {u8} = 8..16;
    }
}
/// What a station says in the second octet of its QoS Control field to its access point.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueSaid {
    /// That it asks for no TXOP: bit 4 is down and the octet is zero. It says nothing of the queue.
    /// SOURCE: IEEE Std 802.11-2024, 9.2.4.5.7 (TXOP Duration Requested subfield).
    NoTxopAsked,
    /// That the size of its queue is unknown, to an HE access point: bit 4 is up, the scaling factor is 3
    /// and the unscaled value 63.
    /// SOURCE: IEEE Std 802.11-2024, 9.2.4.5.6, Table 9-14.
    Unknown,
}

impl QosControl {
    /// The field of a station's frame that says `queue` too.
    pub const fn saying(self, queue: QueueSaid) -> Self {
        match queue {
            QueueSaid::NoTxopAsked => self,
            // Bit 4 is the EOSP of an access point's frames, and of a station's says which the octet is.
            QueueSaid::Unknown => self.with_eosp(true).with_upper(0xff),
        }
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.2.4.6 (HT Control field).
    pub struct HtControl[4] (little) {
        pub vht, with_vht: bool = 0..1;
        pub he, with_he: bool = 1..2;
        pub control, with_control: u32 = 2..32;
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.2.4.1.3 (Type and Subtype subfields).
    pub enum FrameType: u8 [2] { Management = 0, Control = 1, Data = 2, Extension = 3 }
}

oer_portable_values_wire::bitfield! {
    /// The subtype of a management frame.
    /// SOURCE: IEEE Std 802.11-2024, 9.2.4.1.3, Table 9-1 (Valid type and
    /// subtype combinations, type 00).
    pub enum ManagementSubtype: u8 {
        AssociationRequest = 0,
        AssociationResponse = 1,
        ReassociationRequest = 2,
        ReassociationResponse = 3,
        ProbeRequest = 4,
        ProbeResponse = 5,
        TimingAdvertisement = 6,
        Beacon = 8,
        Atim = 9,
        Disassociation = 10,
        Authentication = 11,
        Deauthentication = 12,
        Action = 13,
        ActionNoAck = 14
    }
}

oer_portable_values_wire::bitfield! {
    /// The subtype of a control frame.
    /// SOURCE: IEEE Std 802.11-2024, 9.2.4.1.3, Table 9-1 (Valid type and
    /// subtype combinations, type 01).
    pub enum ControlSubtype: u8 {
        Trigger = 2,
        Tack = 3,
        BeamformingReportPoll = 4,
        VhtNdpAnnouncement = 5,
        ControlFrameExtension = 6,
        ControlWrapper = 7,
        BlockAckRequest = 8,
        BlockAck = 9,
        PsPoll = 10,
        Rts = 11,
        Cts = 12,
        Ack = 13,
        CfEnd = 14,
        CfEndCfAck = 15
    }
}

oer_portable_values_wire::bitfield! {
    /// The subtype of a data frame.
    /// SOURCE: IEEE Std 802.11-2024, 9.2.4.1.3, Table 9-1 (Valid type and
    /// subtype combinations, type 10).
    pub enum DataSubtype: u8 {
        Data = 0,
        Null = 4,
        QosData = 8,
        QosDataCfAck = 9,
        QosDataCfPoll = 10,
        QosDataCfAckCfPoll = 11,
        QosNull = 12,
        QosCfPoll = 14,
        QosCfAckCfPoll = 15
    }
}

#[cfg(test)]
mod fuzz_tests;
#[cfg(test)]
mod header_tests;

impl FrameControlFields {
    /// The Frame Control field of a protocol-version-0 management frame of
    /// `subtype`, every flag clear; `None` for a reserved encoding wider
    /// than the four-bit subtype.
    pub const fn management(subtype: ManagementSubtype) -> Option<Self> {
        Self::of_kind(FrameType::Management, subtype.encoding())
    }
    /// The Frame Control field of a protocol-version-0 control frame of
    /// `subtype`, every flag clear; `None` for a reserved encoding wider
    /// than the four-bit subtype.
    pub const fn control(subtype: ControlSubtype) -> Option<Self> {
        Self::of_kind(FrameType::Control, subtype.encoding())
    }
    const fn of_kind(kind: FrameType, subtype: u8) -> Option<Self> {
        match Self::from_bytes([0; 2])
            .with_kind(kind)
            .with_subtype(subtype as u16)
        {
            Ok(fields) => Some(fields),
            Err(_) => None,
        }
    }
    /// Whether this is a management frame of `subtype`.
    pub const fn is_management(self, subtype: ManagementSubtype) -> bool {
        matches!(self.kind(), FrameType::Management)
            && self.management_subtype().encoding() == subtype.encoding()
    }
    /// Whether this is a control frame of `subtype`.
    pub const fn is_control(self, subtype: ControlSubtype) -> bool {
        matches!(self.kind(), FrameType::Control)
            && self.control_subtype().encoding() == subtype.encoding()
    }
    pub const fn to_ds(self) -> bool {
        self.to_ds_bit()
    }
    pub const fn from_ds(self) -> bool {
        self.from_ds_bit()
    }
}

/// Offset of the Sequence Control field in a data or management MAC header.
///
/// SOURCE: IEEE Std 802.11-2024, 9.3.2.1 (Data frame format) and 9.3.3.1
/// (Management frame format): Sequence Control follows Frame Control,
/// Duration and Addresses 1 to 3.
pub const SEQUENCE_CONTROL_OFFSET: usize = 22;

/// The Sequence Control field of a data or management MPDU; `None` for an
/// MPDU shorter than the field's end.
pub fn sequence_control(mpdu: &[u8]) -> Option<SequenceControl> {
    mpdu.get(SEQUENCE_CONTROL_OFFSET..)?
        .first_chunk::<2>()
        .copied()
        .map(SequenceControl::from_bytes)
}

/// Write the Sequence Control field of a data or management MPDU; `None`,
/// without a change, for an MPDU shorter than the field's end.
pub fn write_sequence_control(mpdu: &mut [u8], sequence_control: SequenceControl) -> Option<()> {
    *mpdu
        .get_mut(SEQUENCE_CONTROL_OFFSET..)?
        .first_chunk_mut::<2>()? = sequence_control.to_bytes();
    Some(())
}

/// Mark an MPDU's encoded Frame Control `field` as a retransmission,
/// preserving its other bits.
pub fn set_retry_bit(field: &mut [u8; 2]) {
    *field = FrameControlFields::from_bytes(*field)
        .with_retry(true)
        .to_bytes();
}

/// Give an encoded MPDU that has a Sequence Control field, whole and unfragmented, the number
/// `sequence` (IEEE Std 802.11-2024, 9.2.3 and 9.2.4.4). A shorter one stays as it is.
pub fn set_sequence_number(mpdu: &mut [u8], sequence: crate::sequence::SequenceNumber) {
    /// Frame Control, Duration and three addresses.
    const BEFORE: usize = 2 + 2 + 3 * 6;
    if let Some((_, rest)) = mpdu.split_first_chunk_mut::<BEFORE>()
        && let Some(field) = rest.first_chunk_mut::<2>()
    {
        *field = sequence.sequence_control().to_bytes();
    }
}

/// Say in an MPDU's encoded Frame Control `field` whether more waits for its receiver,
/// preserving its other bits (IEEE Std 802.11-2024, 9.2.4.1.8).
pub fn set_more_data(field: &mut [u8; 2], more: BufferedTraffic) {
    *field = FrameControlFields::from_bytes(*field)
        .with_more_data(more == BufferedTraffic::Buffered)
        .to_bytes();
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    #[test]
    fn more_data_is_written_both_ways_and_preserves_the_other_fields() {
        let mut field = [0x88, 0x5a];
        set_more_data(&mut field, BufferedTraffic::Buffered);
        assert_eq!(field, [0x88, 0x7a]);
        set_more_data(&mut field, BufferedTraffic::Clear);
        assert_eq!(field, [0x88, 0x5a]);
    }

    #[test]
    fn marking_a_retry_preserves_the_other_frame_control_fields() {
        let mut field = [0x88, 0x01];
        set_retry_bit(&mut field);
        assert_eq!(field, [0x88, 0x09]);
        set_retry_bit(&mut field);
        assert_eq!(field, [0x88, 0x09]);
    }

    #[test]
    fn sequence_control_round_trips_and_a_short_mpdu_is_refused_unchanged() {
        let field = SequenceControl::from_bytes([0x34, 0x12]);
        let mut mpdu = [0_u8; 24];
        write_sequence_control(&mut mpdu, field).unwrap();
        assert_eq!(&mpdu[22..], &[0x34, 0x12]);
        assert_eq!(sequence_control(&mpdu), Some(field));
        let mut short = [0_u8; 23];
        assert_eq!(write_sequence_control(&mut short, field), None);
        assert_eq!(short, [0; 23]);
        assert_eq!(sequence_control(&short), None);
    }
}
