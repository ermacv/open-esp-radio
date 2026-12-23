//! Numeric retained fault reasons. Text is decoded only by next-boot reporting.

/// Stable software diagnostic code; capture never borrows cached reason text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum FaultReason {
    SignalContext = 2,
    ExecutorClaimed = 3,
    LinePublished = 4,
    CounterPublished = 7,
    CounterLatchStuck = 8,
    TimerInstalled = 9,
    TimerBinding = 11,
    TimerBankUnavailable = 12,
    MissingComparator = 14,
    /// A secondary hart's launch did not complete; the hart is not confirmed
    /// held again. Observations: the stage (1 unprovisioned, 2 no entry, 3
    /// handshake used, 4 start refused, 5 not entered, 6 boot word kept, 7
    /// not ready, 8 stack outside, 9 hand-over refused) and its words.
    SecondaryLaunch = 35,
    /// A starting secondary hart stopped in its fault stub. Observations:
    /// kind (1 exception, 2 PMP, 3 PMA, 4 interrupt stack, 5 hand-over),
    /// cause, PC and value.
    SecondaryEarlyFault = 36,
    /// A request to a task on another hart got no answer by its deadline;
    /// the request stays posted. Observations: the request kind/site, the
    /// deadline in microseconds (low, high word) and zero.
    PeerUnanswered = 37,
    /// A liveness supervisor's beat to a task on another hart was not echoed
    /// by its deadline; the beat stays posted. Observations: the beat's
    /// sequence, its deadline in microseconds (low, high word) and the
    /// rounds completed before it.
    LivenessOverdue = 38,
    /// A liveness supervisor's own invariant failed. Observations: the kind
    /// (1 seat occupied, 2 wrong echo, 3 time range), the beat's sequence,
    /// the echo (or zero) and zero.
    LivenessBroken = 39,
    /// A task's waker was woken on another hart than its executor's.
    /// Observations: the executor's software interrupt, the executor's hart,
    /// the waking hart and zero.
    WakerCrossedHarts = 40,
    // A number that named a reason once names no other: an older image's record may
    // hold it (the retired ones are in the record's test).
}

impl FaultReason {
    pub const fn class(self) -> oer_portable_records_diagnostics::fault::Class {
        match self {
            Self::ExecutorClaimed => {
                oer_portable_records_diagnostics::fault::Class::SoftwareInvariant
            }
            Self::LinePublished => {
                oer_portable_records_diagnostics::fault::Class::SoftwareInvariant
            }
            Self::CounterPublished => {
                oer_portable_records_diagnostics::fault::Class::SoftwareInvariant
            }
            Self::CounterLatchStuck => {
                oer_portable_records_diagnostics::fault::Class::UnexpectedHardware
            }
            Self::TimerInstalled => {
                oer_portable_records_diagnostics::fault::Class::SoftwareInvariant
            }
            Self::TimerBinding => oer_portable_records_diagnostics::fault::Class::SoftwareInvariant,
            Self::TimerBankUnavailable => {
                oer_portable_records_diagnostics::fault::Class::SoftwareInvariant
            }
            Self::MissingComparator => {
                oer_portable_records_diagnostics::fault::Class::SoftwareInvariant
            }
            Self::SecondaryLaunch => {
                oer_portable_records_diagnostics::fault::Class::ConfigurationBoot
            }
            Self::SecondaryEarlyFault => {
                oer_portable_records_diagnostics::fault::Class::UnexpectedHardware
            }
            Self::PeerUnanswered => oer_portable_records_diagnostics::fault::Class::Cancellation,
            Self::LivenessOverdue => oer_portable_records_diagnostics::fault::Class::Cancellation,
            Self::LivenessBroken => {
                oer_portable_records_diagnostics::fault::Class::SoftwareInvariant
            }
            Self::WakerCrossedHarts => {
                oer_portable_records_diagnostics::fault::Class::SoftwareInvariant
            }
            Self::SignalContext => {
                oer_portable_records_diagnostics::fault::Class::SoftwareInvariant
            }
        }
    }

    pub(super) const fn from_code(code: u32) -> Option<Self> {
        match code {
            2 => Some(Self::SignalContext),
            3 => Some(Self::ExecutorClaimed),
            4 => Some(Self::LinePublished),
            7 => Some(Self::CounterPublished),
            8 => Some(Self::CounterLatchStuck),
            9 => Some(Self::TimerInstalled),
            11 => Some(Self::TimerBinding),
            12 => Some(Self::TimerBankUnavailable),
            14 => Some(Self::MissingComparator),
            35 => Some(Self::SecondaryLaunch),
            36 => Some(Self::SecondaryEarlyFault),
            37 => Some(Self::PeerUnanswered),
            38 => Some(Self::LivenessOverdue),
            39 => Some(Self::LivenessBroken),
            40 => Some(Self::WakerCrossedHarts),
            _ => None,
        }
    }

    // Only next-boot reporting calls this; fault capture records the enum code.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::SignalContext => "SignalContext",
            Self::ExecutorClaimed => "ExecutorClaimed",
            Self::LinePublished => "LinePublished",
            Self::CounterPublished => "CounterPublished",
            Self::CounterLatchStuck => "CounterLatchStuck",
            Self::TimerInstalled => "TimerInstalled",
            Self::TimerBinding => "TimerBinding",
            Self::TimerBankUnavailable => "TimerBankUnavailable",
            Self::MissingComparator => "MissingComparator",
            Self::SecondaryLaunch => "SecondaryLaunch",
            Self::SecondaryEarlyFault => "SecondaryEarlyFault",
            Self::PeerUnanswered => "PeerUnanswered",
            Self::LivenessOverdue => "LivenessOverdue",
            Self::WakerCrossedHarts => "WakerCrossedHarts",
            Self::LivenessBroken => "LivenessBroken",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::FaultReason;
    #[test]
    fn liveness_reasons_round_trip_their_retained_codes_and_classes() {
        for (reason, name, class) in [
            (
                FaultReason::LivenessOverdue,
                "LivenessOverdue",
                oer_portable_records_diagnostics::fault::Class::Cancellation,
            ),
            (
                FaultReason::LivenessBroken,
                "LivenessBroken",
                oer_portable_records_diagnostics::fault::Class::SoftwareInvariant,
            ),
            (
                FaultReason::WakerCrossedHarts,
                "WakerCrossedHarts",
                oer_portable_records_diagnostics::fault::Class::SoftwareInvariant,
            ),
        ] {
            assert_eq!(FaultReason::from_code(reason as u32), Some(reason));
            assert_eq!(reason.name(), name);
            assert_eq!(reason.class(), class);
        }
    }
}
