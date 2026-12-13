use core::{
    future::{Future, ready},
    task::{Context, Poll, Waker},
};

use super::{PhyRegisterPort, PhyRegisterRunError, run_phy_register};
use crate::calibration::registration::{
    PhyRegisterAction, PhyRegisterCompletion, PhyRegisterExternalBinding,
    PhyRegisterMmioCompletion, PhyRegisterTransition,
};

fn run_ready<F: Future>(future: F) -> F::Output {
    let mut context = Context::from_waker(Waker::noop());
    let mut future = std::pin::pin!(future);
    match future.as_mut().poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("test port unexpectedly waited"),
    }
}

struct StopAfterFirstMmio {
    calls: u8,
}

impl PhyRegisterPort for StopAfterFirstMmio {
    type Error = u8;

    async fn rf_init<'a>(
        &'a mut self,
        _state: &'a mut crate::PhyState,
    ) -> Result<Result<(), crate::fault::PhyFault>, u8> {
        // The run stops at its first MMIO edge, before the RF init.
        Err(0xfd)
    }

    async fn baseband<'a>(
        &'a mut self,
        _state: &'a mut crate::PhyState,
        _channel: crate::channel::ChannelRequest,
    ) -> Result<Result<(), crate::calibration::baseband::PhyBbInitFailure>, u8> {
        // The run stops at its first MMIO edge, before the baseband.
        Err(0xfe)
    }

    fn complete<'a>(
        &'a mut self,
        binding: PhyRegisterExternalBinding,
        _record: &'a mut crate::record::PhyRecord,
    ) -> impl Future<Output = Result<PhyRegisterCompletion, Self::Error>> + 'a {
        self.calls += 1;
        if self.calls != 1 {
            return ready(Err(self.calls));
        }
        let PhyRegisterExternalBinding::Mmio(binding) = binding else {
            return ready(Err(0xff));
        };
        ready(Ok(PhyRegisterCompletion::Mmio(PhyRegisterMmioCompletion {
            action: binding.action(),
        })))
    }
}

#[test]
fn executor_awaits_only_lowered_identity_bound_operations() {
    let mut transition = PhyRegisterTransition::production();
    let mut state = crate::state::PhyState::new(crate::state::PhyConfig::production());
    let mut port = StopAfterFirstMmio { calls: 0 };

    assert_eq!(
        run_ready(run_phy_register(&mut transition, &mut state, &mut port)),
        Err(PhyRegisterRunError::Port(2))
    );
    assert_eq!(port.calls, 2);
    assert!(matches!(
        transition.step_local(&mut state),
        Ok(
            crate::calibration::registration::PhyRegisterLocalStep::External(
                PhyRegisterAction::ForceTxRx(crate::analog::pbus::ForceTxRx::Hold)
            )
        )
    ));
}
