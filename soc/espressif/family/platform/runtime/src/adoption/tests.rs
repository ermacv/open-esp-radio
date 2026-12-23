use super::*;
#[path = "../../../../boot/tests/support/adoption.rs"]
mod support;
use oer_portable_time_values::Duration;
use oer_soc_espressif_family_boot::adoption::{CpuRate, UnsupportedCpuClock};
use oer_soc_espressif_family_interrupt_table::{NoBindings, Router};
use support::{Fake, Hardware, Log, Op};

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
    fn arm_watchdogs(watchdogs: support::Part<'a>) -> support::Part<'a> {
        support::arm(watchdogs)
    }
    fn split(hardware: Hardware<'a>) -> (Hardware<'a>, FakeController) {
        (hardware, FakeController::new(0))
    }
    fn controller(
        interrupts: FakeController,
    ) -> Result<FakeController, oer_soc_espressif_family_contracts_platform::ForeignHart> {
        Ok(interrupts)
    }
}
fn context(controller: FakeController) -> Adopted<FakeController, NoBindings> {
    Adopted {
        router: Router::install(controller, NoBindings).unwrap(),
        #[cfg(chip_vectors)]
        admission: crate::PreAdmission::new(),
    }
}

#[test]
fn runtime_is_published_after_driver_arming_image_preparation_and_mapping() {
    let log = Log::new();
    let ready = complete::<Chip<'_>, _, _, _>(
        log.owners(),
        |hardware| {
            log.push(Op::BeforeMapping);
            hardware
        },
        |controller| {
            log.push(Op::Mapping);
            Ok((23_u32, context(controller)))
        },
    )
    .unwrap();
    let (hardware, mapping, mut adopted) = ready.into_parts();
    assert_eq!(mapping, 23);
    assert_eq!(hardware.resources.id, 15);
    assert!(core::ptr::eq(hardware.resources.log, &log));
    adopted.router().verify().unwrap();
    let events = log.events.borrow();
    let at = |wanted| events.iter().find(|(_, op)| *op == wanted).unwrap().0;
    assert_eq!(
        at(Op::BeforeMapping).checked_duration_since(at(Op::Finish)),
        Some(Duration::from_micros(1))
    );
    assert_eq!(
        at(Op::Mapping).checked_duration_since(at(Op::BeforeMapping)),
        Some(Duration::from_micros(1))
    );
    drop(events);
    assert_eq!(hardware.watchdogs.id, 0);
}

#[test]
fn an_unsupported_cpu_clock_never_reaches_mapping_or_the_image_callback() {
    let unsupported = UnsupportedCpuClock::FractionalDivider;
    let log = Log {
        cpu: CpuRate::Unsupported(unsupported),
        ..Log::new()
    };
    let result = complete::<Chip<'_>, _, NoBindings, ()>(
        log.owners(),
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
    let failure = BootError::WrongHart {
        actual: 1,
        expected: 0,
    };
    let result =
        complete::<Chip<'_>, _, NoBindings, ()>(log.owners(), core::convert::identity, |_| {
            log.push(Op::Mapping);
            Err(failure)
        });
    assert!(matches!(result, Err(Error::Context(actual)) if actual == failure));
    assert_eq!(
        log.operations().iter().filter(|op| **op == Op::Cpu).count(),
        1
    );
    assert_eq!(log.operations().last(), Some(&Op::Mapping));
    assert_eq!(Error::Context(failure).name().as_str(), "interrupt-hart");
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
    use oer_portable_records_diagnostics::fault::{Class, Domain, Record};

    let log = Log::new();
    let output = RefCell::new(Vec::new());
    let mut previous = Record::encode(
        Class::ConfigurationBoot,
        Domain::Boot,
        1,
        0,
        0,
        b"previous boot failure",
    )
    .unwrap();
    let result = complete::<Chip<'_>, _, NoBindings, ()>(
        log.owners(),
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
            Err(BootError::WrongHart {
                actual: 1,
                expected: 0,
            })
        },
    );
    assert!(matches!(
        result,
        Err(Error::Context(BootError::WrongHart { .. }))
    ));
    assert!(previous.peek().is_err());
    assert!(!output.borrow().is_empty());
}
