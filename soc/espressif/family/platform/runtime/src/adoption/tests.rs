use super::*;
#[path = "../../../../boot/tests/support/adoption.rs"]
mod support;
use oer_portable_time_values::Duration;
use oer_soc_espressif_family_boot::adoption::{CpuRate, UnsupportedCpuClock};
use oer_soc_espressif_family_interrupt_table::{NoBindings, Router};
use support::{Fake, Hardware, Log, Op};

oer_soc_espressif_family_interrupt_table::__fake_byte!();
oer_soc_espressif_family_interrupt_table::__fake_controller!();

struct Chip<'a>(core::marker::PhantomData<&'a ()>);
struct Platform;
impl oer_soc_espressif_family_contracts_platform::EarlyText for Platform {
    fn text(_: &[u8]) -> bool {
        true
    }
}
impl<'a> Binding for Chip<'a> {
    type Platform = Platform;
    type Driver = Fake<'a>;
    type Hardware = Hardware<'a>;
    type Interrupts = FakeController;
    type Controller = FakeController;
    fn split(hardware: Hardware<'a>) -> (Hardware<'a>, FakeController) {
        (hardware, FakeController::<0>::new())
    }
    fn controller(
        interrupts: FakeController,
        _hart: oer_portable_machine_riscv::OnHart<{ crate::DEFAULT_HART }>,
    ) -> FakeController {
        interrupts
    }
    fn report_beside(_: &crate::trap::PreviousException, _: &[u8]) -> Result<(), Refused> {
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
    let ready = complete::<Chip<'_>, _, _>(
        log.owners(),
        support::arm,
        |hardware| {
            log.push(Op::BeforeContext);
            hardware
        },
        |controller| {
            log.push(Op::Context);
            Ok(context(controller))
        },
    )
    .unwrap();
    let (hardware, _adopted) = ready.into_parts();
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
fn an_unsupported_cpu_clock_never_reaches_the_context_or_the_image_callback() {
    let unsupported = UnsupportedCpuClock::FractionalDivider;
    let log = Log {
        cpu: CpuRate::Unsupported(unsupported),
        ..Log::new()
    };
    let result = complete::<Chip<'_>, _, NoBindings>(
        log.owners(),
        support::arm,
        |_| panic!("no image callback before successful initialization"),
        |_| panic!("no adoption on initialization failure"),
    );
    assert!(matches!(result, Err(Error::CpuClock(actual)) if actual == unsupported));
    // What it leaves is a chip its watchdog resets.
    assert_eq!(log.operations(), [Op::Cores, Op::Arm, Op::Cpu]);
}

#[test]
fn context_failure_returns_the_original_observation_without_replaying_initialization() {
    let log = Log::new();
    let failure = BootError::NoInterruptStack { hart: 1 };
    let result = complete::<Chip<'_>, _, NoBindings>(
        log.owners(),
        support::arm,
        core::convert::identity,
        |_| {
            log.push(Op::Context);
            Err(failure)
        },
    );
    assert!(matches!(result, Err(Error::Context(actual)) if actual == failure));
    assert_eq!(
        log.operations().iter().filter(|op| **op == Op::Cpu).count(),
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
    for (clock, name) in [
        (UnsupportedCpuClock::UnknownRate, "cpu-clock-rate-unknown"),
        (
            UnsupportedCpuClock::FractionalDivider,
            "cpu-clock-fractional",
        ),
    ] {
        assert_eq!(Error::CpuClock(clock).name().as_str(), name);
    }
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
    let result = complete::<Chip<'_>, _, NoBindings>(
        log.owners(),
        support::arm,
        |hardware| {
            assert!(log.operations().contains(&Op::Console));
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
            hardware.watchdogs
        },
        |_| {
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
