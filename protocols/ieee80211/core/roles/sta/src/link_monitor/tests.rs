use super::*;

const fn ms(milliseconds: u32) -> NonZeroDuration {
    NonZeroDuration::new(oer_portable_time_values::Duration::from_millis(
        milliseconds,
    ))
    .unwrap()
}

fn at(milliseconds: u64) -> Instant {
    Instant::from_micros(milliseconds * 1_000)
}

pub(crate) const POLICY: StaLinkPolicy = StaLinkPolicy {
    silence: ms(6_000),
    answered: ms(3_000),
    probe: ms(500),
    probes: NonZeroU8::new(5).unwrap(),
    directed: 3,
};

/// Behind the silence five probes go, each when the one before it was not answered, the first three
/// to the access point alone; then the access point is lost.
#[test]
fn a_silent_access_point_is_asked_for_and_then_lost() {
    let mut watch = LinkWatch::begin(at(0), &POLICY);
    watch.heard(at(100), &POLICY);
    let mut asked = std::vec::Vec::new();
    let mut now = at(6_100);
    loop {
        let before = Instant::from_micros(now.as_micros() - 1);
        assert_eq!(watch.due(before, &POLICY), None);
        assert_eq!(watch.deadline(ProbeGoes::Now, &POLICY), Some(now));
        match watch.due(now, &POLICY) {
            Some(LinkDue::Probe(to)) => {
                asked.push(to);
                assert_eq!(watch.deadline(ProbeGoes::Later, &POLICY), None);
                watch.probed(now, &POLICY);
            }
            Some(LinkDue::Lost) => break,
            None => panic!("it is due"),
        }
        now = now.saturating_add(ms(500).get());
    }
    assert_eq!(now, at(6_100 + 5 * 500));
    // That it is lost waits for no frame.
    assert_eq!(watch.deadline(ProbeGoes::Later, &POLICY), Some(now));
    let (near, far) = (ProbeTo::AccessPoint, ProbeTo::Everybody);
    assert_eq!(asked, [near, near, near, far, far]);
}

/// Heard again, it has its probes anew: behind a shorter silence at first, and the whole one from the
/// next beacon on.
#[test]
fn an_access_point_that_answers_has_its_probes_anew() {
    let mut watch = LinkWatch::begin(at(0), &POLICY);
    for _ in 0..5 {
        watch.probed(at(6_000), &POLICY);
    }
    watch.heard(at(6_400), &POLICY);
    let until = Some(at(9_400));
    assert_eq!(watch.deadline(ProbeGoes::Now, &POLICY), until);
    let asks = Some(LinkDue::Probe(ProbeTo::AccessPoint));
    assert_eq!(watch.due(at(9_400), &POLICY), asks);
    watch.heard(at(7_000), &POLICY);
    assert_eq!(watch.deadline(ProbeGoes::Now, &POLICY), Some(at(13_000)));
}
