use super::*;

/// Feeds `bytes` and returns the last complete frame as message `M`.
fn receive<M: crate::Message>(
    decoder: &mut FrameDecoder,
    bytes: &[u8],
) -> Option<Result<Envelope<M>, DecodeError>> {
    let mut last = None;
    decoder.feed(M::WIRE_KIND, bytes, |frame| {
        last = Some(frame.and_then(|frame| {
            frame
                .decode::<M>()
                .expect("the frame carries the expected type")
        }));
    });
    last
}
use crate::{Envelope, WireKind};

crate::messages! {
    endpoint Command = "test/command" => Answered;
    topic Answered = "test/answered";
}

/// A command without a body, for the framing alone.
#[derive(
    Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, postcard_schema::Schema,
)]
struct Command;

#[derive(
    Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, postcard_schema::Schema,
)]
struct Answered;

fn command(sequence: u32) -> Envelope<Command> {
    Envelope::new(0x1234_5678_9abc_def0, sequence, 42, sequence, Command)
}

#[test]
fn round_trips_one_byte_at_a_time() {
    let expected = command(7);
    let mut encoder = FrameEncoder::new();
    let frame = encoder.encode(&expected).unwrap();
    let mut decoder = FrameDecoder::new();
    let mut observed = None;
    for byte in frame {
        if let Some(message) = receive(&mut decoder, core::slice::from_ref(byte)) {
            observed = Some(message.unwrap());
        }
    }
    assert_eq!(observed, Some(expected));
    assert_eq!(decoder.counters().frames, 1);
}

#[test]
fn wire_header_is_fixed_and_precedes_the_postcard_body() {
    let expected = command(7);
    let mut encoder = FrameEncoder::new();
    let frame = encoder.encode(&expected).unwrap();
    let mut raw = [0_u8; MAX_RAW_FRAME_BYTES];
    let decoded = cobs::decode(&frame[2..frame.len() - 1], &mut raw).unwrap();

    assert_eq!(&raw[..4], &WIRE_MAGIC);
    assert_eq!(raw[4], FRAMING_VERSION);
    assert_eq!(raw[5], WireKind::Command as u8);
    assert_eq!(
        u64::from_le_bytes(raw[6..14].try_into().unwrap()),
        expected.boot_id
    );
    assert_eq!(
        u32::from_le_bytes(raw[14..18].try_into().unwrap()),
        expected.message_sequence
    );
    assert_eq!(raw[KEY_RANGE], <Command as crate::Message>::KEY.0);
    let payload_length = usize::from(u16::from_le_bytes(raw[LENGTH_RANGE].try_into().unwrap()));
    assert_eq!(decoded, WIRE_HEADER_BYTES + payload_length + CHECKSUM_BYTES);
    assert_eq!(
        postcard::from_bytes::<Command>(
            &raw[WIRE_HEADER_BYTES..WIRE_HEADER_BYTES + payload_length]
        )
        .unwrap(),
        expected.body
    );
}

#[test]
fn a_frame_of_another_type_is_not_decoded_as_this_one() {
    let mut encoder = FrameEncoder::new();
    let frame = encoder
        .encode(&Envelope::new(7, 1, 0, 1, crate::base::GetBootStatus))
        .unwrap();
    let mut decoder = FrameDecoder::new();
    let mut seen = None;
    decoder.feed(WireKind::Command, frame, |result| {
        let frame = result.unwrap();
        assert_eq!(
            frame.key,
            <crate::base::GetBootStatus as crate::Message>::KEY
        );
        seen = Some(frame.decode::<Command>().is_none());
    });
    assert_eq!(seen, Some(true));
    assert_eq!(decoder.counters().frames, 1);
}

#[test]
fn rejects_an_event_on_the_command_endpoint() {
    let expected = Envelope::new(7, 1, 0, 1, Answered);
    let mut encoder = FrameEncoder::new();
    let frame = encoder.encode(&expected).unwrap();
    let mut decoder = FrameDecoder::new();
    let observed = receive::<Command>(&mut decoder, frame);
    assert_eq!(observed, Some(Err(DecodeError::MessageKind)));
    assert_eq!(decoder.counters().message_kind_errors, 1);
    assert_eq!(decoder.counters().deserialize_errors, 0);
}

#[test]
fn leading_delimiter_recovers_from_text_output() {
    let expected = command(9);
    let mut encoder = FrameEncoder::new();
    let frame = encoder.encode(&expected).unwrap();
    const NOISE: &[u8] = b"rom boot text\n";
    let mut input = [0_u8; MAX_WIRE_FRAME_BYTES + NOISE.len()];
    input[..NOISE.len()].copy_from_slice(NOISE);
    input[NOISE.len()..NOISE.len() + frame.len()].copy_from_slice(frame);

    let mut decoder = FrameDecoder::new();
    let mut observed = None;
    decoder.feed(
        WireKind::Command,
        &input[..NOISE.len() + frame.len()],
        |result| {
            if let Ok(frame) = result {
                observed = frame.decode::<Command>().map(Result::unwrap);
            }
        },
    );
    assert_eq!(observed, Some(expected));
}

#[test]
fn rejects_checksum_corruption_and_recovers_for_next_frame() {
    let first = command(1);
    let second = command(2);
    let mut encoder = FrameEncoder::new();
    let mut damaged = [0_u8; MAX_WIRE_FRAME_BYTES];
    let first_frame = encoder.encode(&first).unwrap();
    damaged[..first_frame.len()].copy_from_slice(first_frame);
    let damaged_length = first_frame.len();
    damaged[damaged_length - 3] ^= 0x40;
    let second_frame = encoder.encode(&second).unwrap();

    let mut decoder = FrameDecoder::new();
    let mut errors = 0;
    decoder.feed(WireKind::Command, &damaged[..damaged_length], |result| {
        errors += usize::from(result.is_err());
    });
    let observed = receive(&mut decoder, second_frame).map(Result::unwrap);
    assert_eq!(errors, 1);
    assert_eq!(observed, Some(second));
}

#[test]
fn discards_overfull_noise_until_a_delimiter() {
    let expected = command(3);
    let mut decoder = FrameDecoder::new();
    decoder.feed(WireKind::Command, &[0], |_| {});
    decoder.feed(WireKind::Command, &[0x55; MAX_COBS_FRAME_BYTES + 4], |_| {});
    decoder.feed(WireKind::Command, &[0], |_| {});

    let mut encoder = FrameEncoder::new();
    let frame = encoder.encode(&expected).unwrap();
    let observed = receive(&mut decoder, frame).map(Result::unwrap);
    assert_eq!(observed, Some(expected));
    assert_eq!(decoder.counters().overflows, 1);
}

#[test]
fn an_intact_frame_whose_payload_is_not_its_type_is_a_payload_error() {
    // Equal keys mean equal schemas, so only a defective sender produces
    // this: an intact frame whose body is no value of the type it names.
    let expected = Envelope::new(
        0x1234_5678_9abc_def0,
        9,
        42,
        9,
        crate::base::Rejected(crate::base::RejectReason::BootId),
    );
    let mut encoder = FrameEncoder::new();
    let frame = encoder.encode(&expected).unwrap();
    let encoded = &frame[2..frame.len() - 1];
    let mut raw = [0u8; 64];
    raw[..encoded.len()].copy_from_slice(encoded);
    let length = cobs::decode_in_place(&mut raw[..encoded.len()]).unwrap();
    let protected = length - CHECKSUM_BYTES;
    assert_eq!(
        protected,
        WIRE_HEADER_BYTES + 1,
        "a reject reason is one variant byte"
    );
    raw[WIRE_HEADER_BYTES] = 0x7f;
    let checksum = CRC32C.checksum(&raw[..protected]).to_le_bytes();
    raw[protected..length].copy_from_slice(&checksum);
    let mut reencoded = [0u8; 80];
    reencoded[1] = 0;
    let written = cobs::encode(&raw[..length], &mut reencoded[2..]);
    let frame = &reencoded[..written + 3];

    let mut decoder = FrameDecoder::new();
    let observed = receive::<crate::base::Rejected>(&mut decoder, frame);
    assert_eq!(observed, Some(Err(DecodeError::Payload)));
    assert_eq!(decoder.counters().frames, 1);
}

#[test]
fn a_message_encoded_from_its_reference_frames_like_its_envelope() {
    let expected = command(11);
    let mut encoder = FrameEncoder::new();
    let direct = encoder.encode(&expected).unwrap().to_vec();
    let to = Addressed {
        boot_id: expected.boot_id,
        message_sequence: expected.message_sequence,
        session_id: expected.session_id,
        request_id: expected.request_id,
    };
    let by_reference = encoder.encode_message(to, &expected.body).unwrap().to_vec();
    assert_eq!(by_reference, direct);
    assert_eq!(KEYS.len(), 2, "the test's command and its answer");
}

#[test]
fn invalid_internal_lengths_return_typed_errors() {
    let header = Header {
        kind: WireKind::Command,
        key: <Command as crate::Message>::KEY,
        boot_id: 1,
        message_sequence: 2,
        session_id: 3,
        request_id: 4,
    };
    let mut encoder = FrameEncoder::new();
    for length in [MAX_POSTCARD_BYTES + 1, u16::MAX as usize, usize::MAX] {
        assert_eq!(encoder.frame(&header, length), Err(EncodeError::Serialize));
    }
    let mut decoder = FrameDecoder::new();
    assert_eq!(
        decoder.decode(WireKind::Command, usize::MAX),
        Err(DecodeError::TooShort)
    );
    let mut remaining = &[1, 2, 3][..];
    assert_eq!(take::<4>(&mut remaining), Err(DecodeError::TooShort));
    assert_eq!(remaining, &[1, 2, 3]);
}

#[test]
fn cobs_decoding_agrees_with_the_reference_over_short_frames() {
    const BYTES: [u8; 6] = [0, 1, 2, 3, 5, 0xFF];
    let frames = BYTES.iter().flat_map(|a| {
        BYTES.iter().flat_map(move |b| {
            BYTES.iter().flat_map(move |c| {
                BYTES
                    .iter()
                    .flat_map(move |d| BYTES.iter().map(move |e| [*a, *b, *c, *d, *e]))
            })
        })
    });
    for frame in frames {
        let (mut ours, mut reference) = (frame, frame);
        let decoded = decode_cobs_in_place(&mut ours);
        assert_eq!(
            decoded,
            cobs::decode_in_place(&mut reference).ok(),
            "{frame:?}"
        );
        if let Some(length) = decoded {
            assert_eq!(ours[..length], reference[..length], "{frame:?}");
        }
    }
}

#[test]
fn cobs_decoding_restores_a_block_past_one_code_and_refuses_an_empty_frame() {
    let raw: [u8; 600] = core::array::from_fn(|index| u8::try_from(index % 255 + 1).unwrap());
    let mut encoded = [0; 620];
    let written = cobs::encode(&raw, &mut encoded);
    assert_eq!(
        decode_cobs_in_place(&mut encoded[..written]),
        Some(raw.len())
    );
    assert_eq!(encoded[..raw.len()], raw);
    assert_eq!(decode_cobs_in_place(&mut []), None);
}

/// An overflowing frame yields nothing, and the delimiter that ends its
/// discard opens no frame: text after it is ignored until the next frame's
/// own delimiter, and exactly that good frame decodes.
#[test]
fn an_overflowing_frame_then_a_good_one_decodes_exactly_the_good_one() {
    let expected = command(4);
    let mut encoder = FrameEncoder::new();
    let frame = encoder.encode(&expected).unwrap();
    assert_eq!(frame.first(), Some(&0), "a frame starts with its delimiter");

    const TEXT: &[u8] = b"text between frames";
    const NOISE: usize = MAX_COBS_FRAME_BYTES + 4;
    let mut input = [0x55_u8; 2 + NOISE + TEXT.len() + MAX_WIRE_FRAME_BYTES];
    input[0] = 0;
    input[1 + NOISE] = 0;
    let text = 2 + NOISE;
    input[text..text + TEXT.len()].copy_from_slice(TEXT);
    let good = text + TEXT.len();
    input[good..good + frame.len()].copy_from_slice(frame);

    let mut decoder = FrameDecoder::new();
    let mut results = 0;
    let mut observed = None;
    decoder.feed(WireKind::Command, &input[..good + frame.len()], |result| {
        results += 1;
        observed = result
            .ok()
            .and_then(|frame| frame.decode::<Command>().map(Result::unwrap));
    });
    assert_eq!(results, 1, "only the good frame ends a frame");
    assert_eq!(observed, Some(expected));
    assert_eq!(decoder.counters().overflows, 1);
    assert_eq!(decoder.counters().frames, 1);
}

/// The wire bytes of `command(sequence)`, as the encoder writes them.
struct Wire {
    bytes: [u8; MAX_WIRE_FRAME_BYTES],
    length: usize,
}

impl Wire {
    fn of(sequence: u32) -> Self {
        let mut bytes = [0; MAX_WIRE_FRAME_BYTES];
        let mut encoder = FrameEncoder::new();
        let frame = encoder.encode(&command(sequence)).unwrap();
        bytes[..frame.len()].copy_from_slice(frame);
        Self {
            bytes,
            length: frame.len(),
        }
    }

    fn whole(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    /// The frame cut in its body: its closing delimiter never comes.
    fn torn(&self) -> &[u8] {
        &self.bytes[..self.length / 2]
    }
}

/// Text a device writes between frames.
const LINE: &[u8] = b"OER-DIAG:text between frames\r\n";

/// The sequence numbers of the frames `feed` delivers whole from `parts`,
/// in order, and how many frames it refused.
fn delivered(parts: &[&[u8]]) -> ([Option<u32>; 4], u32) {
    let mut decoder = FrameDecoder::new();
    let mut whole = [None; 4];
    let mut count = 0;
    let mut refused = 0;
    for part in parts {
        decoder.feed(WireKind::Command, part, |result| match result {
            Ok(frame) => {
                if let Some(slot) = whole.get_mut(count) {
                    *slot = Some(frame.message_sequence);
                }
                count += 1;
            }
            Err(_) => refused += 1,
        });
    }
    (whole, refused)
}

#[test]
fn a_torn_frame_followed_at_once_by_a_whole_one_delivers_the_whole_one() {
    let (torn, whole) = (Wire::of(1), Wire::of(2));
    assert_eq!(
        delivered(&[torn.torn(), whole.whole()]),
        ([Some(2), None, None, None], 1)
    );
}

#[test]
fn a_torn_frame_then_text_and_whole_frames_between_text_delivers_both() {
    let (torn, first, second) = (Wire::of(1), Wire::of(2), Wire::of(3));
    assert_eq!(
        delivered(&[torn.torn(), LINE, first.whole(), LINE, second.whole()]),
        ([Some(2), Some(3), None, None], 1)
    );
}

#[test]
fn an_overflowing_run_without_a_delimiter_then_a_whole_frame_delivers_it() {
    let whole = Wire::of(2);
    let run = [0x55; MAX_WIRE_FRAME_BYTES + 4];
    assert_eq!(
        delivered(&[&[0], &run, whole.whole()]),
        ([Some(2), None, None, None], 0)
    );
}

#[test]
fn a_corrupted_whole_frame_then_text_and_a_whole_frame_delivers_it() {
    let (mut corrupted, whole) = (Wire::of(1), Wire::of(2));
    // A body octet changed to another that is no delimiter: the frame is
    // refused at its own closing delimiter.
    let octet = &mut corrupted.bytes[corrupted.length / 2];
    *octet = if *octet == 0x55 { 0x56 } else { 0x55 };
    assert_eq!(
        delivered(&[corrupted.whole(), LINE, whole.whole()]),
        ([Some(2), None, None, None], 1)
    );
}

/// The cause of the recovery above: the frame after a failed one is
/// delivered because the encoder opens every frame with two delimiters,
/// the first to end what came before and the second to open the body.
#[test]
fn a_frame_opens_with_two_delimiters_and_then_its_body() {
    let mut encoder = FrameEncoder::new();
    let frame = encoder.encode(&command(5)).unwrap();
    assert_eq!(frame.get(..2), Some(&[0, 0][..]));
    assert_ne!(frame.get(2), Some(&0), "the body follows at once");
}

#[test]
fn a_body_of_the_largest_length_without_a_zero_is_framed_and_decoded() {
    let header = Header {
        kind: WireKind::Event,
        key: <Answered as crate::Message>::KEY,
        boot_id: u64::MAX,
        message_sequence: u32::MAX,
        session_id: u64::MAX,
        request_id: u32::MAX,
    };
    let mut encoder = FrameEncoder::new();
    encoder.raw[WIRE_HEADER_BYTES..WIRE_HEADER_BYTES + MAX_POSTCARD_BYTES].fill(0xff);
    // Runs of non-zero bytes this long take COBS's every extra code byte.
    let frame = encoder.frame(&header, MAX_POSTCARD_BYTES).unwrap();
    let mut decoder = FrameDecoder::new();
    let mut whole = None;
    decoder.feed(WireKind::Event, frame, |frame| {
        whole = Some(frame.map(|frame| frame.payload == [0xff; MAX_POSTCARD_BYTES]));
    });
    assert_eq!(whole, Some(Ok(true)));
}
