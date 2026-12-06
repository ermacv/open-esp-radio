use oer_chips_esp32s31_hal::peripherals::software_interrupt::{FromCpu0Irq, FromCpu1, FromCpu1Irq};
use oer_chips_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_chips_esp32s31_hal::peripherals::usb_serial_jtag;
use oer_chips_esp32s31_hal::peripherals::watchdog::{
    ArmedRtcWatchdog, RTC_WATCHDOG_FEED_PERIOD_MS, RwdtRegisters,
};
use oer_chips_esp32s31_hal::system::platform::Port;
use oer_chips_esp32s31_hal::system::root::Root;
use oer_chips_esp32s31_platform_board as board;
use oer_chips_esp32s31_platform_runtime::Esp32s31;
use oer_chips_family_platform_executor::Executor;
use oer_portable_embassy_time::EmbassyClock;
use oer_portable_time::Duration;

use crate::report::{Case, Line, Verdict, line, verdict};

oer_chips_family_platform_interrupt_table::interrupt_table! {
    lines: oer_chips_family_platform_runtime::interrupts::LINES,
    handler_attributes: [];
    contexts { app_wake: 1; }
    /// The boot hart's executor's wake (thread mode).
    wake: WakeToken = FromCpu0Irq => oer_chips_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app_wake, hart 0, Hardware;
    /// The boot hart's executor's timer alarm; it only acknowledges and pends.
    alarm: AlarmToken = SystimerAlarm0 => oer_chips_family_platform_executor::alarm_interrupt::<Tasks, 0, SystimerAlarm0>, line 41, context app_wake, hart 0, Hardware;
    /// The line the masked cases raise. It is raised only while `MIE` is
    /// clear and the probe's vectors stand, and lowered before `MIE`
    /// returns: this handler is never entered.
    pended: PendedToken = FromCpu1Irq => pended, line 42, context app_wake, hart 0, Hardware;
}

oer_chips_family_platform_executor::tasks! {
    /// The boot hart's tasks.
    Tasks: Executor<Esp32s31, 0> {
        rtc_watchdog(watchdog: ArmedRtcWatchdog<RwdtRegisters>) = feed_rtc_watchdog;
        observe(line: FromCpu1) = observe;
    }
}

oer_chips_family_platform_runtime::entry!(main, Port);

fn main(handoff: oer_chips_family_platform_runtime::Handoff<Port>) -> ! {
    let Some(root) = Root::take() else {
        fail(oer_portable_diagnostics::name!("root-taken"; 32));
    };
    let ((timer, software, watchdogs), _psram, mut adopted) =
        match oer_chips_family_platform_runtime::adoption::run::<Esp32s31, _, _, _>(
            handoff,
            root.into_runtime(),
            InterruptTable,
            board::BootstrapPsram,
            |hardware| {
                (
                    hardware.system_timer,
                    hardware.software_interrupts,
                    hardware.watchdogs,
                )
            },
        ) {
            Ok(adopted) => adopted.into_parts(),
            Err(error) => fail(error.name()),
        };
    let Some(interrupts) = Interrupts::take() else {
        fail(oer_portable_diagnostics::name!("interrupt-table"; 32));
    };
    let _timers = oer_chips_family_platform_executor::init::<Esp32s31, 0, _, _, _, _>(
        oer_chips_family_platform_executor::systimer::SystemTimer {
            comparators: timer.comparators,
            counter: timer.counter,
        },
        adopted.router(),
        interrupts.alarm,
        timer.alarm0,
    )
    .unwrap_or_else(|failure| failure.reset());
    let _pended = adopted
        .router()
        .bind(interrupts.pended, software.irq1)
        .unwrap_or_else(|error| {
            oer_chips_family_platform_runtime::interrupts::reset_binding::<Port, _>(error)
        });
    let executor = Executor::<Esp32s31, 0>::new(software.line0);
    let watchdog = watchdogs.rtc;
    let pend_line = software.line1;
    text(b"OER-PROBE hart-extensions ready\r\n");
    let (mut router, hart) = match adopted.enable_interrupts() {
        Ok(router) => router,
        Err(error) => fail(error.name()),
    };
    match executor
        .run(
            &hart,
            &mut router,
            interrupts.wake,
            software.irq0,
            (),
            (),
            move |spawner| {
                if Tasks::rtc_watchdog(spawner, watchdog).is_err()
                    || Tasks::observe(spawner, pend_line).is_err()
                {
                    fail(oer_portable_diagnostics::name!("task-start"; 32));
                }
            },
        )
        .unwrap_or_else(|failure| failure.reset()) {}
}

/// The handler of the line the masked cases raise: never entered (see the
/// table).
fn pended(_part: &mut FromCpu1Irq) {}

/// The raised line, as the cases see it.
struct Pend(FromCpu1);

impl crate::cases::Line for Pend {
    fn raise(&self) {
        self.0.raise();
    }

    fn raised(&self) -> bool {
        self.0.raised()
    }

    fn lower(&self) {
        self.0.lower();
    }
}

/// Every case in order, a line each, then the verdict: every case ran to a
/// verdict and the control saw its take. What each case observed is its
/// line; the verdict does not judge the hart.
async fn observe(line_part: FromCpu1) {
    let pend = Pend(line_part);
    let mut complete = true;
    for case in Case::ALL {
        let run = crate::cases::run(case, &pend);
        let mut text_line = Line::new();
        line(case, &run, &mut text_line);
        text(text_line.end());
        if case == Case::Control && verdict(case, &run) != Verdict::Expected {
            complete = false;
        }
    }
    text(if complete {
        b"OER-RESULT: pass hart-extensions\r\n"
    } else {
        b"OER-RESULT: fail hart-extensions\r\n"
    });
}

/// Feed the RTC watchdog for good.
async fn feed_rtc_watchdog(watchdog: ArmedRtcWatchdog<RwdtRegisters>) {
    let period = Duration::from_millis(RTC_WATCHDOG_FEED_PERIOD_MS);
    match watchdog.feed_every(&EmbassyClock, period).await {}
}

/// Write `bytes` through the early writer, within its bounded budget.
fn text(bytes: &[u8]) {
    let _written = usb_serial_jtag::early_text(bytes);
}

/// Retain and report a failed boot step before explicitly resetting the image.
fn fail<const B: usize>(reason: oer_portable_diagnostics::Name<B>) -> ! {
    oer_chips_family_platform_runtime::fatal::boot_failure::<Port>(reason.as_str(), || {
        let _note =
            usb_serial_jtag::fatal_note(&oer_portable_diagnostics::Note::runtime_fail(reason));
    })
}

oer_chips_family_platform_executor::time_driver!(Esp32s31);
