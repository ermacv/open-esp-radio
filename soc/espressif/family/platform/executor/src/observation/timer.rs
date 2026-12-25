//! Timer boundaries routed to the image's executor observer. Timestamps and
//! deadlines retain their low 32 monotonic microsecond bits; consumers use
//! windows shorter than 2^31 us, as for executor activity.
use oer_portable_records_contracts_observer::{Channel, Domain, Event, Kind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Phase {
    Arm = 0,
    Armed = 1,
    Stop = 2,
    Dispatch = 3,
    Dispatched = 4,
}
impl Phase {
    fn decode(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Arm,
            1 => Self::Armed,
            2 => Self::Stop,
            3 => Self::Dispatch,
            4 => Self::Dispatched,
            _ => return None,
        })
    }
}

/// The kind of `executor`'s `phase`: the platform's 64 to 79. A wider pair, which none
/// of the crate's callers makes, wraps.
const fn kind(executor: u8, phase: u8) -> Kind {
    Kind::new(
        Domain::Platform,
        executor
            .wrapping_mul(8)
            .wrapping_add(phase)
            .wrapping_add(64),
    )
}

/// The event kind carries the bounded executor and phase; both payload words
/// remain available for timestamps. Platform kinds 64..79 are reserved here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Timer<const EXECUTOR: u8, const PHASE: u8> {
    pub at_micros: u32,
    /// Arm: the deadline; Dispatch: whether the alarm came; other phases: zero.
    pub value: u32,
}
impl<const E: u8, const P: u8> Event for Timer<E, P> {
    const KIND: Kind = const {
        if E >= 2 || P >= 5 {
            panic!("timer event context is bounded");
        }
        kind(E, P)
    };
    const CHANNEL: Channel = <super::Activity as Event>::CHANNEL;
    fn encode(&self) -> [u32; 2] {
        [self.at_micros, self.value]
    }
    fn decode([at_micros, value]: [u32; 2]) -> Option<Self> {
        Some(Self { at_micros, value })
    }
}
impl<const E: u8, const P: u8> core::fmt::Display for Timer<E, P> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "timer executor={E} phase={P} at_us={} value={}",
            self.at_micros, self.value
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation {
    pub executor: u8,
    pub phase: Phase,
    pub at_micros: u32,
    pub value: u32,
}
impl Observation {
    pub fn of<E: Event>(event: &E) -> Option<Self> {
        // Compare complete kinds: another domain's equal local code is not ours.
        (0..2).find_map(|executor| {
            (0..5).find_map(|phase| {
                if E::KIND != kind(executor, phase) {
                    return None;
                }
                let [at_micros, value] = event.encode();
                Some(Self {
                    executor,
                    phase: Phase::decode(phase)?,
                    at_micros,
                    value,
                })
            })
        })
    }
}

/// Statically dispatch both bounded identities, keeping every observer call
/// visible to the image's stack analysis. No callback table or installation.
#[cfg(all(oer_trace, feature = "chip"))]
pub(crate) fn emit<O: oer_portable_records_contracts_observer::Observer>(
    observer: &O,
    executor: crate::SoftwareInterrupt,
    phase: Phase,
    at: u64,
    value: u64,
) {
    fn deliver<O: oer_portable_records_contracts_observer::Observer, const E: u8>(
        observer: &O,
        phase: Phase,
        at_micros: u32,
        value: u32,
    ) {
        macro_rules! emit {
            ($phase:literal) => {
                oer_portable_records_contracts_observer::observe!(
                    observer,
                    Timer::<E, $phase> { at_micros, value }
                )
            };
        }
        match phase {
            Phase::Arm => emit!(0),
            Phase::Armed => emit!(1),
            Phase::Stop => emit!(2),
            Phase::Dispatch => emit!(3),
            Phase::Dispatched => emit!(4),
        }
    }
    use crate::SoftwareInterrupt;
    let ([at, _], [value, _]) = (crate::words::halves(at), crate::words::halves(value));
    match executor {
        SoftwareInterrupt::Zero => deliver::<O, 0>(observer, phase, at, value),
        SoftwareInterrupt::One => deliver::<O, 1>(observer, phase, at, value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn event_kinds_retain_executor_phase_and_both_timestamp_words() {
        let event = Timer::<1, 3> {
            at_micros: u32::MAX,
            value: 17,
        };
        assert_eq!(Timer::<1, 3>::decode(event.encode()), Some(event));
        assert_eq!(
            Observation::of(&event),
            Some(Observation {
                executor: 1,
                phase: Phase::Dispatch,
                at_micros: u32::MAX,
                value: 17
            })
        );
        assert_eq!(
            Observation::of(&super::super::Activity::new(
                0,
                0,
                0,
                0,
                super::super::Phase::WorkStart
            )),
            None
        );
    }
}
