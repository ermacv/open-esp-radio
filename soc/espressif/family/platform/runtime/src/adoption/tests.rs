use super::*;
#[path = "../../../../boot/tests/support/adoption.rs"]
mod support;
use oer_portable_time_values::Duration;
use oer_soc_espressif_family_interrupt_table::{NoBindings, Router};
use support::{Fake, Hardware, Log, Op};

oer_soc_espressif_family_interrupt_table::__fake_byte!();
oer_soc_espressif_family_interrupt_table::__fake_controller!();

struct Chip<'a>(core::marker::PhantomData<&'a ()>);
struct Platform;
/// A console that takes every line.
struct Heard;
impl EarlyText for Heard {
    fn text(&mut self, _: &[u8]) -> oer_portable_records_diagnostics::Written {
        oer_portable_records_diagnostics::Written::Whole
    }
    fn note(
        &mut self,
        _: &oer_portable_records_diagnostics::Note<'_>,
    ) -> oer_portable_records_diagnostics::Written {
        oer_portable_records_diagnostics::Written::Whole
    }
    fn previous_panic(
        &mut self,
        _: &oer_portable_records_diagnostics::PreviousPanic<'_>,
    ) -> Result<
        oer_portable_records_diagnostics::Written,
        oer_portable_records_diagnostics::PanicTextError,
    > {
        Ok(oer_portable_records_diagnostics::Written::Whole)
    }
}
impl<'a> Binding for Chip<'a> {
    type Platform = Platform;
    type Driver = Fake<'a>;
    type Early = Heard;
    type Hardware = (Hardware<'a>, Heard);
    type Interrupts = FakeController;
    type Controller = FakeController;
    fn split(hardware: Hardware<'a>) -> ((Hardware<'a>, Heard), FakeController) {
        ((hardware, Heard), FakeController::<0>::new())
    }
    fn early<'e>((_, early): &'e mut (Hardware<'a>, Heard)) -> &'e mut Heard {
        early
    }
    fn controller(
        interrupts: FakeController,
        _hart: oer_portable_machine_riscv::OnHart<{ crate::DEFAULT_HART }>,
    ) -> FakeController {
        interrupts
    }
    fn report_beside(
        _: &mut Heard,
        _: &crate::trap::PreviousException,
        _: &[u8],
    ) -> Result<(), Refused> {
        Ok(())
    }
}
fn context(controller: FakeController) -> Adopted<FakeController, NoBindings> {
    Adopted {
        router: Router::install(controller, NoBindings),
        #[cfg(chip_vectors)]
        admission: crate::PreAdmission::new(),
    }
}

#[test]
fn runtime_is_published_after_driver_arming_image_preparation_and_context() {
    let log = Log::new();
    let ready = complete::<Chip<'_>, _>(
        log.owners(),
        support::arm,
        |_| log.push(Op::BeforeContext),
        |_, controller| {
            log.push(Op::Context);
            Ok(context(controller))
        },
    )
    .unwrap();
    let ((hardware, _), _adopted) = ready.into_parts();
    // The console comes through to who prints.
    assert_eq!(hardware.console.id, 11);
    assert_eq!(hardware.resources.id, 15);
    assert!(core::ptr::eq(hardware.resources.log, &log));
    let events = log.events.borrow();
    let at = |wanted| events.iter().find(|(_, op)| *op == wanted).unwrap().0;
    assert_eq!(
        at(Op::BeforeContext).checked_duration_since(at(Op::Finish)),
        Some(Duration::from_micros(1))
    );
    assert_eq!(
        at(Op::Context).checked_duration_since(at(Op::BeforeContext)),
        Some(Duration::from_micros(1))
    );
    drop(events);
    assert_eq!(hardware.watchdogs.id, 0);
}

#[test]
fn a_refused_adoption_never_reaches_the_context_or_the_image_callback() {
    let log = Log::new();
    let result = complete::<Chip<'_>, NoBindings>(
        log.owners(),
        |_| Err(driver::NoSlowClock),
        |_| panic!("no image callback before successful initialization"),
        |_, _| panic!("no adoption on initialization failure"),
    );
    assert!(matches!(result, Err(Error::SlowClock(driver::NoSlowClock))));
    // What it leaves is a chip its watchdog resets.
    assert_eq!(log.operations(), [Op::Cores]);
}

#[test]
fn context_failure_returns_the_original_observation_without_replaying_initialization() {
    let log = Log::new();
    let failure = BootError::NoInterruptStack { hart: 1 };
    let result = complete::<Chip<'_>, NoBindings>(
        log.owners(),
        support::arm,
        |_| {},
        |_, _| {
            log.push(Op::Context);
            Err(failure)
        },
    );
    assert!(matches!(result, Err(Error::Context(actual)) if actual == failure));
    assert_eq!(
        log.operations()
            .iter()
            .filter(|op| **op == Op::Finish)
            .count(),
        1
    );
    assert_eq!(log.operations().last(), Some(&Op::Context));
    assert_eq!(Error::Context(failure).name().as_str(), "interrupt-stack");
    assert_eq!(
        Error::SlowClock(oer_soc_espressif_family_boot::adoption::NoSlowClock)
            .name()
            .as_str(),
        "slow-clock-rate-unknown"
    );
}

#[test]
fn early_reset_and_retained_output_survives_context_admission_failure() {
    use core::cell::RefCell;
    use oer_portable_records_diagnostics::fault::{Class, Domain, Head, Record};

    let log = Log::new();
    let output = RefCell::new(Vec::new());
    let mut previous = Record::EMPTY;
    let head = Head {
        class: Class::ConfigurationBoot,
        domain: Domain::Boot,
        reason: 1,
        hart: 0,
        context: 0,
        start: 0,
    };
    previous.write_text(
        head,
        oer_portable_records_diagnostics::name!("previous boot failure"),
    );
    let result = complete::<Chip<'_>, NoBindings>(
        log.owners(),
        support::arm,
        |(hardware, _)| {
            crate::diagnostics::reset_cause(0, hardware.resources.id.into(), |part| {
                output.borrow_mut().extend_from_slice(part);
                Ok::<_, ()>(())
            })
            .unwrap();
            previous
                .report(|view| {
                    output.borrow_mut().extend_from_slice(view.payload);
                    Ok::<_, ()>(())
                })
                .unwrap();
        },
        |_, _| {
            assert_eq!(
                output.borrow().as_slice(),
                b"reset cause hart=00000000 raw=0000000f retained=best-effort\nprevious boot failure"
            );
            Err(BootError::NoInterruptStack { hart: 1 })
        },
    );
    assert!(matches!(
        result,
        Err(Error::Context(BootError::NoInterruptStack { hart: 1 }))
    ));
    assert!(previous.peek().is_err());
    assert!(!output.borrow().is_empty());
}
