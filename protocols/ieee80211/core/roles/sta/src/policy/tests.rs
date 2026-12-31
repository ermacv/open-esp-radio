use super::*;
use oer_protocols_ieee80211_wire::tsf::ComebackTime;

/// The vendor's numbers, as the crate's README lists them.
pub(crate) const VALUES: StaPolicy = StaPolicy {
    authentication: NonZeroDuration::constant::<1_000_000>(),
    authentications: NonZeroU8::new(3).unwrap(),
    association: StaAssociationPolicy {
        answer: NonZeroDuration::constant::<1_000_000>(),
        retry: NonZeroDuration::constant::<160_000>(),
        comeback: ComebackTime::new(5_000),
        comeback_margin: ComebackTime::new(100),
    },
    sae: StaSaePolicy {
        commit: NonZeroDuration::constant::<4_000_000>(),
        confirm: NonZeroDuration::constant::<2_000_000>(),
    },
    message1: NonZeroDuration::constant::<3_000_000>(),
    message3: NonZeroDuration::constant::<6_000_000>(),
    sa_query: SaQueryNumbers {
        retry: NonZeroDuration::constant::<200_000>(),
        timeout: NonZeroDuration::constant::<1_024_000>(),
    },
    frame: NonZeroDuration::constant::<5_000_000>(),
    link: crate::link_monitor::tests::POLICY,
    unmet_he: UnmetHe::Binding,
};
