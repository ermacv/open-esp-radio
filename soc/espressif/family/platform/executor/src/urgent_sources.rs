//! Cooperative admission observes exactly the sources its image composes.

use core::marker::PhantomData;
use oer_soc_espressif_family_platform_interrupt_table::{InterruptSource, SourceNumber};

mod sealed {
    pub trait Sources {}
}

/// Sources admitted by doorbell construction. `()` declares no urgent source.
/// Images obtain a typed source from the same constructor that checks the
/// doorbell's member, software line and interrupt binding.
pub trait UrgentSources: sealed::Sources {
    /// The immutable source list stored by the receiving executor.
    const SOURCES: &'static [SourceNumber];
}

impl sealed::Sources for () {}
impl UrgentSources for () {
    const SOURCES: &'static [SourceNumber] = &[];
}

/// A doorbell's admitted urgent source, named by its exact member type.
/// Only the doorbell constructor issues this zero-sized observation.
pub struct UrgentSource<Member: InterruptSource> {
    _member: PhantomData<fn() -> Member>,
}

impl<Member: InterruptSource> Copy for UrgentSource<Member> {}
impl<Member: InterruptSource> Clone for UrgentSource<Member> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Member: InterruptSource> UrgentSource<Member> {
    pub(crate) const fn new() -> Self {
        Self {
            _member: PhantomData,
        }
    }
}

impl<Member: InterruptSource> sealed::Sources for UrgentSource<Member> {}
impl<Member: InterruptSource> UrgentSources for UrgentSource<Member> {
    const SOURCES: &'static [SourceNumber] = &[Member::SOURCE];
}

pub(crate) fn pending(
    sources: &[SourceNumber],
    is_pending: impl FnMut(SourceNumber) -> bool,
) -> bool {
    sources.iter().copied().any(is_pending)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::{InterruptSource, SourceNumber, UrgentSource, UrgentSources};

    struct FromCpu3Irq;
    impl oer_soc_espressif_family_platform_interrupt_table::InterruptSource for FromCpu3Irq {
        const SOURCE: SourceNumber = SourceNumber::new(68);
    }

    fn sources<U: UrgentSources>(_: U) -> &'static [SourceNumber] {
        U::SOURCES
    }

    #[test]
    fn empty_composition_reads_no_pending_bank() {
        assert!(!super::pending(sources(()), |_| panic!(
            "no source was declared"
        )));
    }

    #[test]
    fn a_noncopy_members_urgent_observation_can_serve_both_local_executors() {
        let urgent = UrgentSource::<FromCpu3Irq>::new();
        assert_eq!(core::mem::size_of_val(&urgent), 0);
        assert_eq!(sources(urgent), &[FromCpu3Irq::SOURCE]);
        assert!(super::pending(sources(urgent), |source| source == FromCpu3Irq::SOURCE));
    }

    #[test]
    fn only_composed_sources_stop_admission() {
        let [quiet, raised] = [71, 105].map(SourceNumber::new);
        let mut reads = std::vec::Vec::new();
        assert!(super::pending(&[quiet, raised], |source| {
            reads.push(source);
            source == raised
        }));
        assert_eq!(reads, [quiet, raised]);
        assert!(!super::pending(&[quiet], |source| source == raised));
    }
}
