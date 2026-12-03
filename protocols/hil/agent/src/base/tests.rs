use crate::test_messages::{Trigger, Triggered};
use oer_protocols_hil_protocol::base::{ImageKeyPage, sorted_keys};

crate::__requests! {
    enum WatchdogRequest (sessions = false) {
        Test(crate::test_messages::Probe),
    }
}
use crate::test_messages::{Probe, ProbeMode};
use oer_protocols_hil_protocol::{Envelope, FrameEncoder, Key};

use super::*;

const BOOT: u64 = 42;

const SERVED: [Key; 5] = sorted_keys([
    GetImageKeys::KEY,
    GetBootStatus::KEY,
    GetPostMortemCheckpoints::KEY,
    GetLinkHealth::KEY,
    Probe::KEY,
]);

/// An intake with the decoder the console would lend it.
struct Feeder {
    intake: Intake<'static>,
    decoder: oer_protocols_hil_protocol::FrameDecoder,
}

impl Feeder {
    fn receive_byte<C: Requests>(&mut self, byte: u8, sent: Sent) -> Option<Request<C>> {
        self.intake.receive_byte(&mut self.decoder, byte, sent)
    }
}

fn intake() -> Feeder {
    Feeder {
        intake: Intake::new(BOOT, ImageKeySet::new(&SERVED).unwrap(), 0, 0),
        decoder: oer_protocols_hil_protocol::FrameDecoder::new(),
    }
}

fn send<M: Message, C: Requests>(
    intake: &mut Feeder,
    boot: u64,
    session: u64,
    body: M,
) -> Request<C> {
    let mut encoder = FrameEncoder::new();
    let bytes = encoder
        .encode(&Envelope::new(boot, 1, session, 7, body))
        .unwrap();
    let mut requests = bytes
        .iter()
        .filter_map(|byte| intake.receive_byte::<C>(*byte, Sent::default()));
    let request = requests.next().expect("one complete request");
    assert!(requests.next().is_none(), "one request only");
    request
}

fn answer<C>(request: Request<C>) -> Answer {
    match request {
        Request::Answer(identity, answer) => {
            assert_eq!(identity.request_id, 7);
            answer
        }
        Request::Serve(..) => panic!("the base module answers this request"),
    }
}

#[test]
fn the_base_module_answers_its_requests() {
    let mut intake = intake();
    match answer(send::<_, NoRequests>(&mut intake, BOOT, 0, GetBootStatus)) {
        Answer::Boot => {}
        other => panic!("{other:?}"),
    }
    match answer(send::<_, NoRequests>(
        &mut intake,
        BOOT,
        0,
        GetImageKeys { first: 0 },
    )) {
        Answer::ImageKeys(first) => {
            let ImageKeyPage { total, keys, .. } = intake.intake.image_keys().page(first);
            assert_eq!(total, 5);
            assert_eq!(keys.as_slice(), &SERVED);
        }
        other => panic!("{other:?}"),
    }
    match answer(send::<_, NoRequests>(&mut intake, BOOT, 0, GetLinkHealth)) {
        Answer::Link(link) => assert_eq!(link.rx_frames, 3),
        other => panic!("{other:?}"),
    }
}

#[test]
fn image_key_discovery_needs_no_boot_but_every_other_request_does() {
    let mut intake = intake();
    assert!(matches!(
        answer(send::<_, NoRequests>(
            &mut intake,
            0,
            0,
            oer_protocols_hil_protocol::base::GetHello
        )),
        Answer::Hello(_)
    ));
    assert!(matches!(
        answer(send::<_, NoRequests>(&mut intake, 41, 0, GetBootStatus)),
        Answer::Rejected(RejectReason::BootId)
    ));
}

#[test]
fn a_request_of_no_served_type_is_unsupported() {
    let mut intake = intake();
    assert!(matches!(
        answer(send::<_, NoRequests>(&mut intake, BOOT, 0, Trigger)),
        Answer::Rejected(RejectReason::Unsupported)
    ));
}

#[test]
fn the_image_serves_its_own_requests_outside_sessions() {
    let mut intake = intake();
    let request = Probe(ProbeMode::Complete);
    match send::<_, WatchdogRequest>(&mut intake, BOOT, 0, request) {
        Request::Serve(identity, WatchdogRequest::Test(served)) => {
            assert_eq!((identity.request_id, served), (7, request));
        }
        Request::Answer(_, answer) => panic!("{answer:?}"),
    }
    assert!(matches!(
        answer(send::<_, WatchdogRequest>(&mut intake, BOOT, 3, request)),
        Answer::Rejected(RejectReason::InvalidState)
    ));
    assert!(matches!(
        answer(send::<_, WatchdogRequest>(
            &mut intake,
            BOOT,
            3,
            GetBootStatus
        )),
        Answer::Rejected(RejectReason::InvalidState)
    ));
}

#[test]
fn an_image_with_sessions_keeps_them() {
    crate::__requests! {
        enum Sessioned (sessions = true) {
            Reset(Trigger),
        }
    }
    let mut intake = intake();
    match send::<_, Sessioned>(&mut intake, BOOT, 9, Trigger) {
        Request::Serve(identity, Sessioned::Reset(Trigger)) => {
            assert_eq!(identity.session_id, 9);
        }
        _ => panic!("an image with sessions serves a request of one"),
    }
}

#[test]
fn every_request_of_one_chunk_is_handed_over_in_order() {
    let mut intake = intake();
    let mut encoder = FrameEncoder::new();
    let mut chunk = Vec::new();
    for request_id in [3, 4] {
        chunk.extend_from_slice(
            encoder
                .encode(&Envelope::new(BOOT, 1, 0, request_id, GetLinkHealth))
                .unwrap(),
        );
    }
    let mut seen = Vec::new();
    for byte in chunk {
        if let Some(request) = intake.receive_byte::<NoRequests>(byte, Sent::default()) {
            let Request::Answer(identity, Answer::Link(link)) = request else {
                panic!("a link health answer");
            };
            seen.push((identity.request_id, link.rx_frames));
        }
    }
    assert_eq!(seen, [(3, 1), (4, 2)]);
}

crate::__requests! {
    #[expect(dead_code, reason = "the test mounts the service for its keys alone")]
    enum Mounted (sessions = false) {
        Watchdog(Probe),
        Again(crate::test_messages::Retrigger),
        #[cfg(any())]
        Absent(crate::test_messages::Switch),
    }
}

crate::__requests! {
    enum Sharing (sessions = false) {
        Reset(Trigger),
    }
}

crate::image_keys! {
    MOUNTED = [Mounted, Sharing]
}

#[test]
fn a_service_reports_its_endpoints_and_their_responses() {
    use crate::test_messages::{ProbeArmed, Retrigger};
    assert_eq!(
        Mounted::KEYS,
        [Probe::KEY, ProbeArmed::KEY, Retrigger::KEY, Triggered::KEY]
    );
}

#[test]
fn a_mounted_request_is_served_and_rejects_foreign_boots_and_sessions() {
    let mut intake = intake();
    assert!(matches!(
        send::<_, Sharing>(&mut intake, BOOT, 0, Trigger),
        Request::Serve(_, Sharing::Reset(Trigger))
    ));
    for (boot, session, reason) in [
        (BOOT - 1, 0, RejectReason::BootId),
        (BOOT, 1, RejectReason::InvalidState),
    ] {
        assert!(matches!(
            answer(send::<_, Sharing>(&mut intake, boot, session, Trigger)),
            Answer::Rejected(actual) if actual == reason
        ));
    }
}

#[test]
fn an_image_reports_the_base_module_and_each_shared_key_once() {
    use crate::test_messages::{ProbeArmed, Retrigger};
    let mut expected: Vec<Key> = Base::KEYS.to_vec();
    expected.extend([
        Probe::KEY,
        ProbeArmed::KEY,
        Retrigger::KEY,
        Trigger::KEY,
        Triggered::KEY,
    ]);
    expected.sort();
    assert_eq!(MOUNTED.keys(), expected.as_slice());
    assert!(!MOUNTED.contains(crate::test_messages::Switch::KEY));
}
