//! Stable action identities for calibration timing.
use crate::channel::PhyChipChannelAction as Channel;

pub(crate) fn channel(action: &Channel) -> u8 {
    match action {
        Channel::SetAgc { .. } => 1,
        Channel::ForceTxRx(_) => 2,
        Channel::SetBbpllCalibration { .. } => 3,
        Channel::Temperature => 4,
        Channel::StartFrequencySwitch { .. } => 5,
        Channel::DelayMicros { .. } => 6,
        Channel::ClearFrequencySwitch => 7,
        Channel::AwaitFrequencyReadyEdge { .. } => 8,
        Channel::ConfigureNrx { .. } => 9,
        Channel::ConfigureBssCbw { .. } => 10,
        Channel::ConfigureRxCompensation => 11,
        Channel::WriteI2c { .. } => 12,
        Channel::CalculateTxGain(_) => 13,
        Channel::PublishTxGain(_) => 14,
        Channel::ReadI2c { .. } => 15,
        Channel::PublishTxCapCommandMemory { .. } => 16,
        Channel::ConfigureChannelCbw { .. } => 17,
        Channel::ClearDcMemory => 18,
        Channel::Complete(_) | Channel::Failed(_) => 0,
    }
}
