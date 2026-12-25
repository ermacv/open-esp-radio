use super::Running;
use crate::SoftwareInterrupt::{One, Zero};
use oer_portable_machine_riscv::clic::{Control, HartLevel};

/// Levels of the image's contexts on one core, as the interrupt controller
/// runs them: thread mode, the radio executor (P2), the radio interrupts (the `radio` level).
const THREAD: HartLevel = HartLevel::THREAD;
const RADIO_EXECUTOR: HartLevel = Control::level::<2, 3>().hart_level();
const RADIO_INTERRUPT: HartLevel = Control::level::<3, 3>().hart_level();

#[test]
fn no_context_runs_before_an_executor_enters() {
    let running = Running::new();
    assert_eq!(running.at(THREAD), None);
    assert_eq!(running.at(RADIO_INTERRUPT), None);
}

#[test]
fn a_hardware_interrupt_that_preempts_the_thread_executor_is_not_its_context() {
    let running = Running::new();
    running.enter(Zero, THREAD, || {
        assert_eq!(running.at(THREAD), Some(Zero));
        // A hardware interrupt preempts the run loop: the executor stays
        // entered beneath it, but the interrupt is not its context.
        assert_eq!(running.at(RADIO_INTERRUPT), None);
        assert_eq!(
            running.at(THREAD),
            Some(Zero),
            "the run loop resumes as itself"
        );
    });
    assert_eq!(running.at(THREAD), None);
}

#[test]
fn a_hardware_interrupt_that_preempts_the_interrupt_executor_is_not_its_context() {
    let running = Running::new();
    running.enter(Zero, THREAD, || {
        // The radio executor preempts the application's run loop.
        running.enter(One, RADIO_EXECUTOR, || {
            assert_eq!(running.at(RADIO_EXECUTOR), Some(One));
            // A radio interrupt preempts the radio executor's poll.
            assert_eq!(running.at(RADIO_INTERRUPT), None);
            // Nor does the preempted run loop's level name the radio
            // executor's context, nor its own while it is preempted.
            assert_eq!(running.at(THREAD), None);
        });
        assert_eq!(running.at(THREAD), Some(Zero), "the run loop is restored");
        assert_eq!(running.at(RADIO_EXECUTOR), None);
    });
}
