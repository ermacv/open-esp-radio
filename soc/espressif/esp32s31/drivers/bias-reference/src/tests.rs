//! The reference on the journal of register accesses, behind the analog bus's model: a
//! device whose calibrations come to the codes a test gives.

use core::cell::{Cell, RefCell};
use oer_portable_machine_mmio::{Block, Shut};
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{Entry, JournalLog, RunInstant, Unmarked};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::{
    AnalogAsWritten, AnalogSpace, Command, HostScript, OnTheBus, ReadWrite, bus_view,
};
use oer_soc_espressif_esp32s31_pac::instances;
use oer_soc_espressif_esp32s31_pac::{
    analog_i2c::Address, i2c_ana_mst::I2cAnaMst, i2c_ana_mst_mem::PhyI2cCommandRam,
};
use oer_soc_espressif_esp32s31_testing_models::bus_alone::BusAlone;
use oer_soc_espressif_family_boot::wait::BootBudget;
use std::{collections::VecDeque, rc::Rc, vec::Vec};

use super::*;

mod pair;

const fn wait(name: &'static str, bound: Duration) -> BootWait {
    match BootWait::new(name, bound) {
        Ok(wait) => wait,
        Err(_) => panic!("a nonzero bound"),
    }
}

const WAITS: Waits = Waits {
    bus: wait("bias-bus", Duration::from_millis(1)),
    calibration: wait("bias-calibration", Duration::from_millis(10)),
};

/// How long a calibration took from the reset let go to both flags, over ninety of them on one board: the
/// quickest and the slowest.
///
/// SOURCE: HW_S31_BIAS_REFERENCE_20261225.
const QUICK: HostIdle = HostIdle::AfterEachCommand(Duration::from_micros(950));
const SLOW: HostIdle = HostIdle::AfterEachCommand(Duration::from_micros(1_600));

/// The reference as the bus meets it.
#[derive(Debug)]
struct Reference {
    /// The block's bytes; before a write, register 0 lets the calibration run.
    bytes: AnalogAsWritten,
    /// The code it came to.
    code: Cell<u8>,
    /// What each calibration anew comes to, in order.
    next: RefCell<VecDeque<u8>>,
    /// How a calibration made anew ends; the power-on's has.
    ends: HostIdle,
    /// When the last one was let go; none before the first.
    began: Cell<Option<RunInstant>>,
}

impl Reference {
    fn new(code: u8, next: &[u8], ends: HostIdle) -> Self {
        Self {
            bytes: AnalogAsWritten::new(0),
            code: Cell::new(code),
            next: RefCell::new(next.iter().copied().collect()),
            ends,
            began: Cell::new(None),
        }
    }
}

/// Register 0 as it read on three boards.
const RUNNING: u8 = 0x1f;

/// The device behind a bus, which the test keeps in hand too.
struct Behind(Rc<Reference>);

impl AnalogSpace for Behind {
    fn written(&self, address: Address, byte: u8, now: RunInstant) {
        if address == IR_RESETB.address() {
            let before = self.0.bytes.byte(address).unwrap_or(RUNNING);
            if IR_RESETB.extract(before) == 0 && IR_RESETB.extract(byte) == 1 {
                self.0.began.set(Some(now));
                let code = self.0.next.borrow_mut().pop_front();
                self.0
                    .code
                    .set(code.expect("a calibration that the test gave"));
            }
        }
        self.0.bytes.written(address, byte, now);
    }

    fn answer(&self, address: Address, now: RunInstant) -> u8 {
        if address == CODE.address() {
            self.0.code.get()
        } else if address == O_DONE_FLAG.address() {
            // The bandgap's flag stands meanwhile, as it did on s31-a.
            if self.0.ends.idle(now, self.0.began.get()) {
                0x49
            } else {
                0x48
            }
        } else if address == IR_RESETB.address() {
            self.0.bytes.byte(address).unwrap_or(RUNNING)
        } else {
            self.0.bytes.byte(address).unwrap_or(0x07)
        }
    }
}

type Log = JournalLog<BusAlone<Behind>, Unmarked>;
type Bus<'l> = oer_portable_machine_mmio::hook::Hooked<'l, Log, instances::I2cAnaMst>;

/// `steps` over the bus with `reference` behind it: the commands, and what they answered.
fn over<T>(
    reference: &Rc<Reference>,
    idle: HostIdle,
    steps: impl FnOnce(Master<'_, Bus<'_>>, &BootDeadline<'_, dyn Clock<Boot> + '_>) -> T,
) -> (Vec<Command>, T) {
    let log: Log = JournalLog::new(BusAlone::new(
        HostScript::Idle(idle),
        Behind(Rc::clone(reference)),
    ));
    let answered = {
        let log = &log;
        let mut bus = AnalogBus::new(
            Shut::new(I2cAnaMst::new(Block::hooked_at(log, instances::I2cAnaMst))),
            PhyI2cCommandRam::new(Block::hooked_at(log, instances::I2cAnaMstMem)),
        );
        let clock = log.read_time();
        let clock: &dyn Clock<Boot> = &clock;
        let budget = BootBudget::below(Duration::from_millis(100), Duration::from_secs(9))
            .expect("below the watchdog");
        steps(
            bus.opened(&()).master(),
            &BootDeadline::start(clock, budget),
        )
    };
    let commands = bus_view(&log.entries())
        .into_iter()
        .filter_map(|(_, entry)| match entry {
            Entry::Mark(OnTheBus::Command(command)) => Some(command),
            _ => None,
        })
        .collect();
    (commands, answered)
}

fn taken(reference: &Rc<Reference>, maker: Option<u8>) -> Result<Taken, BiasFailure> {
    over(reference, HostIdle::AtFirstRead, |master, deadline| {
        take(master, maker.map(BiasCode::new), WAITS, deadline)
    })
    .1
}

fn own(code: u8, calibrations: usize) -> Result<Taken, BiasFailure> {
    Ok(Taken::Own {
        code: BiasCode::new(code),
        calibrations: Length::new(calibrations).expect("no more than the tries"),
    })
}

#[test]
fn the_makers_code_is_forced_and_the_byte_s_other_bits_stay() {
    let reference = Rc::new(Reference::new(82, &[], QUICK));
    assert_eq!(
        taken(&reference, Some(79)),
        Ok(Taken::Maker(BiasCode::new(79)))
    );
    assert_eq!(reference.bytes.byte(EXT_CODE.address()), Some(79));
    // The brownout's threshold, 7, lies in the same byte.
    assert_eq!(reference.bytes.byte(IR_FORCE_CODE.address()), Some(0x47));
}

/// A good calibration is not touched, at the ends of the failed band's neighbours either.
#[test]
fn a_good_calibration_is_left_alone() {
    for code in [0, 84, 89, 125, 131, 255] {
        let reference = Rc::new(Reference::new(code, &[], QUICK));
        assert_eq!(taken(&reference, None), own(code, 0));
        assert!(reference.bytes.written_bytes().is_empty(), "{code}");
    }
}

#[test]
fn a_failed_calibration_is_made_anew_until_it_is_good() {
    for code in 126..=130 {
        let reference = Rc::new(Reference::new(code, &[87], SLOW));
        assert_eq!(taken(&reference, None), own(87, 1));
        // The calibration runs on, the byte's other bits as they were.
        assert_eq!(reference.bytes.byte(IR_RESETB.address()), Some(RUNNING));
    }
    let reference = Rc::new(Reference::new(128, &[129, 127, 86], SLOW));
    assert_eq!(taken(&reference, None), own(86, 3));
}

#[test]
fn a_reference_that_stays_at_the_search_s_beginning_ends_the_start() {
    let reference = Rc::new(Reference::new(127, &[128, 129, 130, 87], SLOW));
    assert_eq!(
        taken(&reference, None),
        Err(BiasFailure::Stuck(BiasCode::new(130)))
    );
    assert_eq!(reference.next.borrow().len(), 1, "three were made");
}

#[test]
fn a_calibration_that_does_not_end_is_a_wait_by_its_name() {
    let reference = Rc::new(Reference::new(128, &[87], HostIdle::NeverAfterCommand));
    assert_eq!(
        taken(&reference, None),
        Err(BiasFailure::Calibration(WaitFailure::TimedOut(
            "bias-calibration"
        )))
    );
    // The reset is let go all the same.
    assert_eq!(reference.bytes.byte(IR_RESETB.address()), Some(RUNNING));
}

#[test]
fn a_bus_that_does_not_answer_is_the_bus_s_fault() {
    let reference = Rc::new(Reference::new(87, &[], QUICK));
    let (_, answered) = over(&reference, HostIdle::Never, |master, deadline| {
        take(master, None, WAITS, deadline)
    });
    assert!(matches!(
        answered,
        Err(BiasFailure::Bus(Fault {
            exhausted: WaitFailure::TimedOut("bias-bus"),
            ..
        }))
    ));
}
