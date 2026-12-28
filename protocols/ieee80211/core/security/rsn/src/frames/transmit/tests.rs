use super::*;
use crate::EapolKeyFrame;
use crate::test_engine::software;

/// A message is written into the front of its place and signed there; what lies behind it stays,
/// and a place that is one octet short takes nothing.
#[test]
fn a_message_is_written_and_signed_in_its_place() {
    let kck = Kck::copy_from(&[7; 16]);
    let message = RsnSigned {
        fields: message4(Akm::Psk, ReplayCounter::new(9)),
        akm: Akm::Psk,
        kck: &kck,
    };
    let mut place = [0xee; 128];
    let written = message.write(&mut place, &mut software()).unwrap();
    assert_eq!(written.len(), 99);
    assert_eq!(place[99..], [0xee; 29]);
    let key = EapolKeyFrame::parse(&place[..99]).unwrap();
    assert_eq!(key.message(), crate::EapolKeyMessage::PairwiseMessage4);
    assert_ne!(key.mic(), &[0; 16]);
    let mut short = [0xee; 98];
    assert_eq!(
        message.write(&mut short, &mut software()),
        Err(RsnUnwritten::Encode(EapolEncodeError::BufferTooSmall {
            required: 99
        }))
    );
    assert_eq!(short, [0xee; 98]);
}
