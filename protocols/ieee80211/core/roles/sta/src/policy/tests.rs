use super::*;
use oer_protocols_ieee80211_wire::tsf::ComebackTime;

/// The vendor's numbers, as the crate's README lists them.
pub(crate) const VALUES: StaPolicyValues = StaPolicyValues {
    authentication: Duration::from_secs(1),
    authentications: NonZeroU8::new(3).unwrap(),
    association: StaAssociationPolicy {
        answer: Duration::from_secs(1),
        retry: Duration::from_millis(160),
        comeback: ComebackTime::new(5_000),
        comeback_margin: ComebackTime::new(100),
    },
    sae: StaSaePolicy {
        commit: Duration::from_secs(4),
        confirm: Duration::from_secs(2),
    },
    message1: Duration::from_secs(3),
    message3: Duration::from_secs(6),
    sa_query: SaQueryNumbers {
        retry: Duration::from_millis(200),
        timeout: Duration::from_millis(1_024),
    },
    frame: Duration::from_secs(5),
    link: crate::link_monitor::tests::POLICY,
};

#[test]
fn a_policy_has_no_zero_time() {
    let policy = StaPolicy::new(VALUES).unwrap();
    assert_eq!(*policy.values(), VALUES);
    let zeros: [fn(&mut StaPolicyValues) -> &mut Duration; 13] = [
        |values| &mut values.authentication,
        |values| &mut values.association.answer,
        |values| &mut values.association.retry,
        |values| &mut values.sae.commit,
        |values| &mut values.sae.confirm,
        |values| &mut values.message1,
        |values| &mut values.message3,
        |values| &mut values.sa_query.retry,
        |values| &mut values.sa_query.timeout,
        |values| &mut values.frame,
        |values| &mut values.link.silence,
        |values| &mut values.link.answered,
        |values| &mut values.link.probe,
    ];
    for (time, zero) in zeros.into_iter().enumerate() {
        let mut values = VALUES;
        *zero(&mut values) = Duration::ZERO;
        assert_eq!(StaPolicy::new(values), Err(StaPolicyZeroTime), "{time}");
    }
}
