//! Numeric retained fault reasons, named by the next start's report alone.

use oer_protocols_host_link_line::text;
use oer_protocols_host_link_wire::Text;

/// Stable software diagnostic code; capture never borrows cached reason text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum FaultReason {
    CounterLatchStuck = 8,
    /// A secondary hart's launch did not complete; the hart is not confirmed
    /// held again. Observations: the stage (1 unprovisioned, 2 no entry, 3
    /// handshake used, 4 start refused, 5 not entered, 6 boot word kept, 7
    /// not ready, 8 stack outside, 9 hand-over refused) and its words.
    SecondaryLaunch = 35,
    /// A starting secondary hart stopped in its fault stub. Observations:
    /// kind (1 exception, 2 PMP, 3 PMA, 4 interrupt stack, 5 hand-over),
    /// cause, PC and value.
    SecondaryEarlyFault = 36,
    /// The external memory that the program lies in did not get its clock back. Observations: which step
    /// failed (1 a wait's bound, 2 its deadline, 3 a transaction of the analog bus, 4 another), and the
    /// address and the length of the wait's name in the image.
    MemoryWithoutClock = 41,
    // A number that named a reason once names no other: an older image's record may
    // hold it (the retired ones are in the record's test).
}

impl FaultReason {
    pub const fn class(self) -> crate::fault_record::Class {
        match self {
            Self::CounterLatchStuck => crate::fault_record::Class::UnexpectedHardware,
            Self::SecondaryLaunch => crate::fault_record::Class::ConfigurationBoot,
            Self::SecondaryEarlyFault | Self::MemoryWithoutClock => {
                crate::fault_record::Class::UnexpectedHardware
            }
        }
    }

    pub(super) const fn from_code(code: u32) -> Option<Self> {
        match code {
            8 => Some(Self::CounterLatchStuck),
            35 => Some(Self::SecondaryLaunch),
            36 => Some(Self::SecondaryEarlyFault),
            41 => Some(Self::MemoryWithoutClock),
            _ => None,
        }
    }

    /// Its name, which HIL's agent answers.
    pub const fn name(self) -> &'static str {
        match self {
            Self::CounterLatchStuck => "CounterLatchStuck",
            Self::SecondaryLaunch => "SecondaryLaunch",
            Self::SecondaryEarlyFault => "SecondaryEarlyFault",
            Self::MemoryWithoutClock => "MemoryWithoutClock",
        }
    }

    /// Its name, as a line of the next start says it. Only that reporting asks it: the capture
    /// of a fault records the enum's code.
    pub(super) fn text(self) -> Text {
        match self {
            Self::CounterLatchStuck => text!("CounterLatchStuck"),
            Self::SecondaryLaunch => text!("SecondaryLaunch"),
            Self::SecondaryEarlyFault => text!("SecondaryEarlyFault"),
            Self::MemoryWithoutClock => text!("MemoryWithoutClock"),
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
                crate::fault_record::Class::ConfigurationBoot,
            ),
            (
                FaultReason::CounterLatchStuck,
                "CounterLatchStuck",
                crate::fault_record::Class::UnexpectedHardware,
            ),
            (
                FaultReason::MemoryWithoutClock,
                "MemoryWithoutClock",
                crate::fault_record::Class::UnexpectedHardware,
            ),
        ] {
            assert_eq!(FaultReason::from_code(reason as u32), Some(reason));
            assert_eq!(reason.name(), name);
            assert_eq!(reason.class(), class);
        }
    }
}
