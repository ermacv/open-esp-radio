//! The PHY's one fault type: a variant a cause of its hardware. Which wait
//! ran out, and on what transaction, is the diagnostic record's
//! ([`crate::record::PhyRecord`]).

/// A procedure that did not end: its hardware did not answer within the
/// procedure's bound, or answered outside what the procedure admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyFault {
    /// An analog-bus transaction's host stayed busy past its wait.
    AnalogBus,
    /// A PBUS force test stayed busy past its wait.
    Pbus,
    /// The frequency control did not report its selected frequency ready
    /// within its poll.
    FrequencyReady,
    /// The temperature sensor's DAC, read from the bus, is none of its
    /// table's.
    TemperatureDac,
    /// The DC/IQ estimator did not report ready within its poll.
    EstimatorReady,
    /// The power detector's SAR did not report a conversion ready within
    /// its poll.
    SarReady,
    /// The TX DC comparators did not report their measurement ready within
    /// their poll.
    TxDcReady,
}

/// A take-down of plain writes meets no fault.
impl From<core::convert::Infallible> for PhyFault {
    fn from(never: core::convert::Infallible) -> Self {
        match never {}
    }
}
