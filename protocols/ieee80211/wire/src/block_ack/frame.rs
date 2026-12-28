//! Stateless Block Ack Action body parsing and wire identifiers.
//!
//! Received bytes reach this module; nothing here panics on them.

use crate::action::{ActionCategory, BlockAckActionCode};
use crate::frame::{ControlSubtype, FrameControlFields};
use crate::management::DialogToken;
use crate::qos::Tid;
use crate::sequence::{SequenceControl, SequenceNumber};
use crate::status::{ReasonCode, StatusCode};
use oer_protocols_ieee802_wire::Eui48;

pub const ADDBA_ACTION_BODY_LEN: usize = 9;
/// Category, Block Ack Action, DELBA Parameter Set and Reason Code.
///
/// SOURCE: IEEE Std 802.11-2024, 9.6.4.4 (DELBA frame format).
pub const DELBA_ACTION_BODY_LEN: usize = 6;

/// The A-MSDU Supported subfield of a Block Ack Parameter Set: the
/// agreement's frames may carry A-MSDUs, or not (IEEE Std 802.11-2024,
/// 9.4.1.13).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AmsduSupport {
    Supported,
    NotSupported,
}

/// The Initiator subfield of a DELBA Parameter Set: the originator or the
/// recipient of the agreement tears it down (IEEE Std 802.11-2024,
/// 9.4.1.16).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DelbaInitiator {
    Originator,
    Recipient,
}

/// A Block Ack agreement's window: the Buffer Size of an agreement, 1 to
/// 1023 MPDUs (IEEE Std 802.11-2024, 9.4.1.13, a ten-bit field).
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct BlockAckWindow(oer_portable_values_bounded::bits::U16<10>);

impl BlockAckWindow {
    /// `mpdus`, when it is 1 to 1023.
    pub const fn new(mpdus: u16) -> Option<Self> {
        match oer_portable_values_bounded::bits::U16::new(mpdus) {
            Ok(field) if mpdus != 0 => Some(Self(field)),
            _ => None,
        }
    }

    /// The window of `MPDUS`, checked where it is written.
    pub const fn constant<const MPDUS: u16>() -> Self {
        const {
            if MPDUS == 0 || MPDUS > 1023 {
                panic!("a Block Ack window is 1 to 1023 MPDUs");
            }
        }
        Self(oer_portable_values_bounded::bits::U16::constant::<MPDUS>())
    }

    /// The MPDUs.
    pub const fn get(self) -> u16 {
        self.0.get()
    }

    /// This window, or `bound` where that is smaller.
    pub const fn at_most(self, bound: Self) -> Self {
        if bound.get() < self.get() {
            bound
        } else {
            self
        }
    }
}

/// A Block Ack window of at most `MOST` MPDUs, what holds an agreement's
/// frames: the bound is met where the window is made, and nobody who is
/// handed it asks again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowWithin<const MOST: usize>(BlockAckWindow);

impl<const MOST: usize> WindowWithin<MOST> {
    /// The widest.
    pub const WHOLE: Self = {
        let window = match oer_portable_values_bounded::Index::<{ 1 << u16::BITS }>::new(MOST) {
            Ok(window) => BlockAckWindow::new(window.to_u16()),
            Err(_) => None,
        };
        match window {
            Some(window) => Self(window),
            None => panic!("a Block Ack window is 1 to 1023 MPDUs"),
        }
    };

    /// `window`, or the widest where that is smaller.
    pub const fn of(window: BlockAckWindow) -> Self {
        Self(window.at_most(Self::WHOLE.0))
    }

    /// The window.
    pub const fn window(self) -> BlockAckWindow {
        self.0
    }
}

/// The Buffer Size subfield of a Block Ack Parameter Set (IEEE Std
/// 802.11-2024, 9.4.1.13): a window, or zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BufferSize {
    /// Zero: in a request, the originator names no size, and the
    /// recipient chooses the window.
    Unnamed,
    Window(BlockAckWindow),
}

impl BufferSize {
    /// The subfield holding `field`.
    pub const fn of_field(field: oer_portable_values_bounded::bits::U16<10>) -> Self {
        if field.get() == 0 {
            Self::Unnamed
        } else {
            Self::Window(BlockAckWindow(field))
        }
    }

    /// Its ten bits.
    pub const fn field(self) -> oer_portable_values_bounded::bits::U16<10> {
        match self {
            Self::Unnamed => oer_portable_values_bounded::bits::U16::constant::<0>(),
            Self::Window(BlockAckWindow(field)) => field,
        }
    }
}

/// Encode an immediate-policy ADDBA Request action body.
///
/// The session owner supplies the dialog token, timeout and starting sequence;
/// the wire encoder owns the BA Parameter Set and field order.
pub fn encode_addba_request(
    dialog_token: DialogToken,
    tid: Tid,
    window: BlockAckWindow,
    timeout: BlockAckTimeout,
    amsdu: AmsduSupport,
    starting_sequence: SequenceNumber,
) -> [u8; ADDBA_ACTION_BODY_LEN] {
    // A request names the buffer it asks for.
    let parameters = AddbaParameters::immediate(amsdu, tid, BufferSize::Window(window));
    let [p0, p1] = parameters.to_bytes();
    let [t0, t1] = timeout.to_bytes();
    let [s0, s1] = starting_sequence.sequence_control().to_bytes();
    // SOURCE: IEEE Std 802.11-2024, 9.6.4.2 (ADDBA Request frame format):
    // Category, Block Ack Action, Dialog Token, Block Ack Parameter Set,
    // Block Ack Timeout Value, Block Ack Starting Sequence Control.
    [
        ActionCategory::BLOCK_ACK.value(),
        BlockAckActionCode::ADDBA_REQUEST.value(),
        dialog_token.value(),
        p0,
        p1,
        t0,
        t1,
        s0,
        s1,
    ]
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockAckAction {
    AddbaRequest {
        dialog_token: DialogToken,
        parameters: AddbaParameters,
        timeout: BlockAckTimeout,
        starting_sequence: SequenceNumber,
    },
    AddbaResponse {
        dialog_token: DialogToken,
        status: StatusCode,
        parameters: AddbaParameters,
        timeout: BlockAckTimeout,
    },
    Delba {
        tid: Tid,
        initiator: DelbaInitiator,
        reason: ReasonCode,
    },
}

/// Parse the body of one IEEE 802.11 Block Ack Action frame.
///
/// This is a stateless leaf: it only reads the supplied bytes and does not
/// allocate, wait, access global state or call into the vendor library.
pub fn parse_block_ack_action(body: &[u8]) -> Option<BlockAckAction> {
    let [category, action, fields @ ..] = body else {
        return None;
    };
    if ActionCategory::new(*category) != ActionCategory::BLOCK_ACK {
        return None;
    }
    let mut reader = oer_portable_values_wire::Reader::new(fields);
    match BlockAckActionCode::new(*action) {
        // SOURCE: IEEE Std 802.11-2024, 9.6.4.2 (ADDBA Request frame
        // format).
        BlockAckActionCode::ADDBA_REQUEST => Some(BlockAckAction::AddbaRequest {
            dialog_token: DialogToken::new(reader.u8().ok()?),
            parameters: AddbaParameters::from_bytes(reader.read().ok()?),
            timeout: BlockAckTimeout::from_bytes(reader.read().ok()?),
            starting_sequence: SequenceNumber::from_sequence_control(SequenceControl::from_bytes(
                reader.read().ok()?,
            )),
        }),
        // SOURCE: IEEE Std 802.11-2024, 9.6.4.3 (ADDBA Response frame
        // format).
        BlockAckActionCode::ADDBA_RESPONSE => Some(BlockAckAction::AddbaResponse {
            dialog_token: DialogToken::new(reader.u8().ok()?),
            status: crate::management::StatusCodeField::from_bytes(reader.read().ok()?).code(),
            parameters: AddbaParameters::from_bytes(reader.read().ok()?),
            timeout: BlockAckTimeout::from_bytes(reader.read().ok()?),
        }),
        // SOURCE: IEEE Std 802.11-2024, 9.6.4.4 (DELBA frame format).
        BlockAckActionCode::DELBA => {
            let parameters = DelbaParameters::from_bytes(reader.read().ok()?);
            Some(BlockAckAction::Delba {
                tid: parameters.tid(),
                initiator: if parameters.initiator() {
                    DelbaInitiator::Originator
                } else {
                    DelbaInitiator::Recipient
                },
                reason: crate::management::ReasonCodeField::from_bytes(reader.read().ok()?).code(),
            })
        }
        _ => None,
    }
}

/// A BlockAckReq's Frame Control: control subtype 8, every flag clear.
const BLOCK_ACK_REQUEST_FRAME_CONTROL: FrameControlFields =
    FrameControlFields::from_bytes([0x84, 0x00]);

/// Length of a Compressed BlockAckReq frame without its FCS.
pub const BLOCK_ACK_REQUEST_LEN: usize = 20;

/// Encode one Basic-policy Compressed BlockAckReq for `tid` whose window
/// starts at `starting_sequence`.
///
/// Frame Control is control subtype 8 with no flags and Duration is zero;
/// BAR Control carries normal Ack Policy, no Multi-TID, a compressed bitmap
/// and the TID; the Starting Sequence Control has fragment number zero.
///
/// SOURCE(esp32s31): `libpp[pp.o]::ppPrepareBarFrame` writes Frame Control 0x0084
/// once and never a Duration; `libpp[pp.o]::ppFillAMPDUBar(tid, ra, ta, ssn)` copies RA
/// and TA, writes BAR Control `(tid << 12) | 0x0004` and Starting Sequence
/// Control `ssn << 4`, and clears the Retry bit.
pub fn encode_block_ack_request(
    receiver: Eui48,
    transmitter: Eui48,
    tid: Tid,
    starting_sequence: SequenceNumber,
) -> [u8; BLOCK_ACK_REQUEST_LEN] {
    let mut frame = [0_u8; BLOCK_ACK_REQUEST_LEN];
    crate::encoding::write_array::<0, _, _>(
        &mut frame,
        &BLOCK_ACK_REQUEST_FRAME_CONTROL.to_bytes(),
    );
    crate::encoding::write_array::<4, _, _>(&mut frame, &receiver.octets());
    crate::encoding::write_array::<10, _, _>(&mut frame, &transmitter.octets());
    let control = BarControlFields::from_bytes([4, 0]).with_tid(tid);
    crate::encoding::write_array::<16, _, _>(&mut frame, &control.to_bytes());
    crate::encoding::write_array::<18, _, _>(
        &mut frame,
        &starting_sequence.sequence_control().to_bytes(),
    );
    frame
}

/// Why an ADDBA Response body could not be written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxAddbaResponseError {
    InvalidBodyLength(usize),
}

/// Write one successful immediate BlockAck response into an owned action body.
///
/// A-MSDU is deliberately not advertised by the initial strict RX path.
pub fn write_successful_addba_response(
    body: &mut [u8],
    dialog_token: DialogToken,
    tid: Tid,
    window: BlockAckWindow,
) -> Result<(), RxAddbaResponseError> {
    let length = body.len();
    let Ok(body) = <&mut [u8; ADDBA_ACTION_BODY_LEN]>::try_from(body) else {
        return Err(RxAddbaResponseError::InvalidBodyLength(length));
    };
    // A successful agreement has a buffer.
    *body = encode_addba_response(
        dialog_token,
        StatusCode::SUCCESS,
        tid,
        BufferSize::Window(window),
        BlockAckTimeout::NEVER,
        AmsduSupport::NotSupported,
    );
    Ok(())
}

/// Write a finite rejection for a syntactically parsed ADDBA request.
///
/// The request fields remain evidence in the response, but status owns the
/// semantic outcome. No software session or hardware bank may accompany this
/// body.
pub fn write_declined_addba_response(
    body: &mut [u8],
    dialog_token: DialogToken,
    tid: Tid,
    requested: BufferSize,
) -> Result<(), RxAddbaResponseError> {
    let length = body.len();
    let Ok(body) = <&mut [u8; ADDBA_ACTION_BODY_LEN]>::try_from(body) else {
        return Err(RxAddbaResponseError::InvalidBodyLength(length));
    };
    *body = encode_addba_response(
        dialog_token,
        StatusCode::REQUEST_DECLINED,
        tid,
        requested,
        BlockAckTimeout::NEVER,
        AmsduSupport::NotSupported,
    );
    Ok(())
}

/// Encode one immediate-policy ADDBA Response action body.
///
/// SOURCE: IEEE Std 802.11-2024, 9.6.4.3 (ADDBA Response frame format:
/// Category, Block Ack Action, Dialog Token, Status Code, Block Ack
/// Parameter Set and Block Ack Timeout Value).
///
pub const fn encode_addba_response(
    dialog_token: DialogToken,
    status: StatusCode,
    tid: Tid,
    buffer: BufferSize,
    timeout: BlockAckTimeout,
    amsdu: AmsduSupport,
) -> [u8; ADDBA_ACTION_BODY_LEN] {
    let [p0, p1] = AddbaParameters::immediate(amsdu, tid, buffer).to_bytes();
    let [s0, s1] = crate::management::StatusCodeField::of(status).to_bytes();
    let [t0, t1] = timeout.to_bytes();
    [
        ActionCategory::BLOCK_ACK.value(),
        BlockAckActionCode::ADDBA_RESPONSE.value(),
        dialog_token.value(),
        s0,
        s1,
        p0,
        p1,
        t0,
        t1,
    ]
}

/// Encode one DELBA action body tearing down `tid`'s agreement.
///
/// SOURCE: IEEE Std 802.11-2024, 9.6.4.4 (DELBA frame format).
pub fn encode_delba(
    tid: Tid,
    initiator: DelbaInitiator,
    reason: ReasonCode,
) -> [u8; DELBA_ACTION_BODY_LEN] {
    let parameters = DelbaParameters::from_bytes([0; 2])
        .with_tid(tid)
        .with_initiator(initiator == DelbaInitiator::Originator);
    let [p0, p1] = parameters.to_bytes();
    let [r0, r1] = crate::management::ReasonCodeField::of(reason).to_bytes();
    [
        ActionCategory::BLOCK_ACK.value(),
        BlockAckActionCode::DELBA.value(),
        p0,
        p1,
        r0,
        r1,
    ]
}

/// One received Compressed BlockAckReq: a single-TID request whose bitmap
/// answer is compressed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompressedBlockAckRequest {
    pub receiver: Eui48,
    pub transmitter: Eui48,
    pub tid: Tid,
    pub starting_sequence: SequenceNumber,
}

oer_portable_values_wire::bitfield! {
    /// The variant of a BlockAckReq, and of a BlockAck, whose BA Type names
    /// these alike.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.3.1.7.1 and Table 9-36 (BlockAckReq
    /// frame variant encoding); 9.3.1.8.1 and Table 9-37 (BlockAck frame
    /// variant encoding).
    pub enum BlockAckVariant: u8 {
        ExtendedCompressed = 1,
        Compressed = 2,
        MultiTid = 3,
        Gcr = 6,
        GlkGcr = 10,
    }
}

/// Parse a Compressed BlockAckReq of protocol version 0.
///
/// `None` for another frame, a frame with To/From DS, Protected, More
/// Fragments or Order set, another BAR variant, a starting sequence with a
/// nonzero fragment number or a frame shorter than the request.
///
/// SOURCE: IEEE Std 802.11-2024, 9.3.1.7 (BlockAckReq frame format) and
/// 9.3.1.7.1 (BAR Control field).
pub fn parse_compressed_block_ack_request(frame: &[u8]) -> Option<CompressedBlockAckRequest> {
    let (&[f0, f1, _, _], rest) = frame.split_first_chunk::<4>()?;
    let control = FrameControlFields::from_bytes([f0, f1]);
    if control.version() != 0
        || !control.is_control(ControlSubtype::BlockAckRequest)
        || control.ds() != 0
        || control.protected()
        || control.more_fragments()
        || control.order()
    {
        return None;
    }
    let (&receiver, rest) = rest.split_first_chunk::<{ Eui48::LEN }>()?;
    let (&transmitter, rest) = rest.split_first_chunk::<{ Eui48::LEN }>()?;
    let (&[c0, c1, s0, s1], _) = rest.split_first_chunk::<4>()?;
    let parameters = BarControlFields::from_bytes([c0, c1]);
    if parameters.bar_type() != BlockAckVariant::Compressed {
        return None;
    }
    let sequence = SequenceControl::from_bytes([s0, s1]);
    if sequence.fragment() != 0 {
        return None;
    }
    Some(CompressedBlockAckRequest {
        receiver: Eui48::new(receiver),
        transmitter: Eui48::new(transmitter),
        tid: parameters.tid(),
        starting_sequence: SequenceNumber::from_sequence_control(
            crate::sequence::SequenceControl::from_bytes([s0, s1]),
        ),
    })
}

oer_portable_values_wire::bitfield! {
    /// The Block Ack Policy subfield of a Block Ack Parameter Set.
    /// SOURCE: IEEE Std 802.11-2024, 9.4.1.13 (Block Ack Parameter Set
    /// field).
    pub enum BlockAckPolicy: u8 [1] { Delayed = 0, Immediate = 1 }
}
oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.1.13 (Block Ack Parameter Set
    /// field).
    pub struct AddbaParameters[2] (little) {
        pub amsdu, with_amsdu: bool = 0..1;
        pub policy, with_policy: (BlockAckPolicy) = 1..2;
        pub tid, with_tid: (Tid) = 2..6;
        buffer_size_field, with_buffer_size_field: (u16) = 6..16;
    }
}

impl AddbaParameters {
    /// The parameters of an agreement under `policy` for `tid` and
    /// `buffer`.
    pub const fn new(
        policy: BlockAckPolicy,
        amsdu: AmsduSupport,
        tid: Tid,
        buffer: BufferSize,
    ) -> Self {
        Self::from_bytes([0; 2])
            .with_amsdu(matches!(amsdu, AmsduSupport::Supported))
            .with_policy(policy)
            .with_tid(tid)
            .with_buffer_size_field(buffer.field())
    }

    /// An immediate agreement's parameters; [`Self::new`].
    /// Whether A-MSDUs may go under the agreement.
    pub const fn amsdu_support(self) -> AmsduSupport {
        if self.amsdu() {
            AmsduSupport::Supported
        } else {
            AmsduSupport::NotSupported
        }
    }

    pub const fn immediate(amsdu: AmsduSupport, tid: Tid, buffer: BufferSize) -> Self {
        Self::new(BlockAckPolicy::Immediate, amsdu, tid, buffer)
    }

    /// The Buffer Size subfield.
    pub const fn buffer_size(self) -> BufferSize {
        BufferSize::of_field(self.buffer_size_field())
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.1.14 (Block Ack Timeout Value
    /// field), in time units.
    pub struct BlockAckTimeout[2] (little) {
        time_units, with_time_units: {u16} = 0..16;
    }
}

impl BlockAckTimeout {
    /// The agreement ends by no timeout.
    pub const NEVER: Self = Self::from_bytes([0; 2]);

    /// The field holding `timeout`; zero is [`Self::NEVER`].
    pub const fn of(timeout: crate::tsf::TimeUnits) -> Self {
        Self::from_bytes([0; 2]).with_time_units(timeout.get())
    }

    /// After how long without a frame exchange of it the agreement ends; `None`: never.
    pub const fn after(self) -> Option<crate::tsf::TimeUnits> {
        match self.time_units() {
            0 => None,
            units => Some(crate::tsf::TimeUnits::new(units)),
        }
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.1.16 (DELBA Parameter Set
    /// field).
    pub struct DelbaParameters[2] (little) {
        pub initiator, with_initiator: bool = 11..12;
        pub tid, with_tid: (Tid) = 12..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.3.1.7.1 (BAR Control field). Its
    /// bit 0, the BAR Ack Policy of earlier editions, is reserved there.
    pub struct BarControlFields[2] (little) {
        pub ack_policy, with_ack_policy: bool = 0..1;
        pub bar_type, with_bar_type: [BlockAckVariant] = 1..5;
        pub tid, with_tid: (Tid) = 12..16;
    }
}

#[cfg(test)]
mod tests;
