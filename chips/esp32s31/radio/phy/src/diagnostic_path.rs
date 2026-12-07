//! The variant paths of the PHY's errors, for diagnostics that do not
//! format. Each `match` is exhaustive: a new variant breaks the build.

use oer_portable_diagnostics::{DiagPath, DiagnosticPath};

impl<E: DiagnosticPath> DiagnosticPath for crate::executor::PhyParamTrackingRunError<E> {
    fn push_path(&self, path: &mut DiagPath) {
        match self {
            Self::Port(error) => {
                path.name("Port");
                error.push_path(path);
            }
            Self::Transition(error) => {
                path.name("Transition");
                error.push_path(path);
            }
            Self::ParentEdgeLimit => path.name("ParentEdgeLimit"),
        }
    }
}

impl DiagnosticPath for crate::tracking::calibration::PhyCalibrationTrackingFailure {
    fn push_path(&self, path: &mut DiagPath) {
        path.name(match self {
            Self::PbusClearTimedOut => "PbusClearTimedOut",
            Self::Dcode(_) => "Dcode",
            Self::RxGain(_) => "RxGain",
            Self::Channel(_) => "Channel",
            Self::TxDcPwdet(_) => "TxDcPwdet",
        });
    }
}

impl DiagnosticPath for crate::tracking::parameters::PhyParamTrackingTransitionError {
    fn push_path(&self, path: &mut DiagPath) {
        path.name(match self {
            Self::WrongCompletion => "WrongCompletion",
            Self::AlreadyComplete => "AlreadyComplete",
        });
    }
}

#[cfg(test)]
mod tests {
    use oer_portable_diagnostics::DiagPath;

    use crate::tracking::calibration::PhyCalibrationTrackingFailure;

    #[test]
    fn a_calibration_tracking_failure_names_its_step() {
        assert_eq!(
            DiagPath::of(&PhyCalibrationTrackingFailure::PbusClearTimedOut).names(),
            ["PbusClearTimedOut"]
        );
        assert_eq!(
            DiagPath::of(&PhyCalibrationTrackingFailure::TxDcPwdet(
                crate::fault::PhyFault::AnalogBus
            ))
            .names(),
            ["TxDcPwdet"]
        );
    }
}
