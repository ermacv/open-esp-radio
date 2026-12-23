//! Numeric retained fault reasons. Text is decoded only by next-boot reporting.

/// Stable software diagnostic code; capture never borrows cached reason text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum FaultReason {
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
    /// A level task's waker was woken on another hart than its own. Observations:
    /// 255 (an older image names an executor's software interrupt here), the task's
    /// hart, the waking hart and zero.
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
            Self::WakerCrossedHarts => {
                oer_portable_records_diagnostics::fault::Class::SoftwareInvariant
            }
        }
    }

    pub(super) const fn from_code(code: u32) -> Option<Self> {
        match code {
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
            40 => Some(Self::WakerCrossedHarts),
            _ => None,
        }
    }

    // Only next-boot reporting calls this; fault capture records the enum code.
    pub const fn name(self) -> &'static str {
        match self {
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
            Self::WakerCrossedHarts => "WakerCrossedHarts",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::FaultReason;
    #[test]
    fn reasons_round_trip_their_retained_codes_and_classes() {
        for (reason, name, class) in [
            (
                FaultReason::SecondaryLaunch,
                "SecondaryLaunch",
                oer_portable_records_diagnostics::fault::Class::ConfigurationBoot,
            ),
            (
                FaultReason::CounterLatchStuck,
                "CounterLatchStuck",
                oer_portable_records_diagnostics::fault::Class::UnexpectedHardware,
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
