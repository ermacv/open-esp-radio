//! Executor boundaries on the platform monotonic microsecond clock.
//! Times wrap modulo 2^32, like the trace record's microsecond field. Collectors
//! sample more often than half that period (about 35 minutes). Work spans include
//! preemption; only idle spans (bracketed with interrupts masked) measure CPU idle.
use oer_portable_records_contracts_observer::{Channel, Domain, Event, Kind};
#[cfg(any(feature = "chip", test))]
use oer_portable_time_values::Duration;
pub mod timer;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Phase {
    WorkStart = 0,
    WorkEnd = 1,
    IdleStart = 2,
    IdleEnd = 3,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Activity {
    pub at_micros: u32,
    pub executor: u8,
    pub hart: u8,
    pub level: u8,
    pub phase: Phase,
}
impl Activity {
    /// The boundary `at` that time of the counter, whose low 32 bits of microseconds the
    /// record keeps.
    #[cfg(any(feature = "chip", test))]
    pub const fn new<const HARTS: usize>(
        at: Duration,
        executor: crate::SoftwareInterrupt,
        hart: oer_portable_values_bounded::Index<HARTS>,
        level: oer_portable_machine_riscv::clic::HartLevel,
        phase: Phase,
    ) -> Self {
        let [at_micros, _] = crate::words::halves(at.as_micros());
        Self {
            at_micros,
            executor: executor as u8,
            hart: hart.to_u8(),
            level: level.byte(),
            phase,
        }
    }
    pub fn of<E: Event>(event: &E) -> Option<Self> {
        (E::KIND == Self::KIND)
            .then(|| Self::decode(event.encode()))
            .flatten()
    }
}
impl Event for Activity {
    const KIND: Kind = Kind::new(Domain::Platform, 40);
    const CHANNEL: Channel = const {
        match Channel::new(Domain::Platform, 7) {
            Ok(channel) => channel,
            Err(_) => panic!("executor channel is in the platform range"),
        }
    };
    fn encode(&self) -> [u32; 2] {
        [
            self.at_micros,
            u32::from_le_bytes([self.executor, self.hart, self.level, self.phase as u8]),
        ]
    }
    fn decode([at_micros, context]: [u32; 2]) -> Option<Self> {
        let [executor, hart, level, phase] = context.to_le_bytes();
        let phase = match phase {
            0 => Phase::WorkStart,
            1 => Phase::WorkEnd,
            2 => Phase::IdleStart,
            3 => Phase::IdleEnd,
            _ => return None,
        };
        Some(Self {
            at_micros,
            executor,
            hart,
            level,
            phase,
        })
    }
}
impl core::fmt::Display for Activity {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let phase = match self.phase {
            Phase::WorkStart => "WorkStart",
            Phase::WorkEnd => "WorkEnd",
            Phase::IdleStart => "IdleStart",
            Phase::IdleEnd => "IdleEnd",
        };
        write!(
            f,
            "executor {} hart {} level {} {phase} at_us={}",
            self.executor, self.hart, self.level, self.at_micros
        )
    }
}
oer_portable_records_trace::event_set!(pub ExecutorEvents: Activity);

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries_round_trip_and_refuse_unknown_phases() {
        for phase in [
            Phase::WorkStart,
            Phase::WorkEnd,
            Phase::IdleStart,
            Phase::IdleEnd,
        ] {
            let event = Activity::new(
                Duration::from_micros(u64::from(u32::MAX)),
                crate::SoftwareInterrupt::One,
                oer_portable_values_bounded::Index::<2>::constant::<1>(),
                oer_portable_machine_riscv::clic::Control::level::<2, 3>().hart_level(),
                phase,
            );
            assert_eq!(Activity::decode(event.encode()), Some(event));
        }
        assert_eq!(Activity::decode([0, 4 << 24]), None);
    }
}
