#![no_std]
#![forbid(unsafe_code)]

//! The LP system's bias reference: the bandgap from which the regulators and the analog
//! blocks have their voltages and currents. [`take`] sets it once, at the bootstrap's start,
//! before the brownout detector is armed and before any PLL is set up.
//!
//! **A chip with its maker's code** has it written as the external code, and forced.
//!
//! **A chip without one** runs on the code that the reference came to by itself as the power
//! came. That calibration fails at times: its search ends where it begins, and its flags
//! stand as behind a good one. So the code is read, and one that lies there is calibrated
//! anew, [`TRIES`] times at most; then the start fails.
//!
//! **Departures from the vendor**, each with its pair (`src/tests/pair.rs`):
//! - he does all of it at a power-on alone. Ours needs no level of the reset: the maker's
//!   code is a constant, and a good calibration is left as it is, whenever it was made;
//! - he calibrates at every power-on, whatever stands there, and looks at no code. Each
//!   calibration drops the USB for a moment, and a failed one would go on unseen;
//! - he goes to the crystal for it. Here the harts stay at the clock the start has: the
//!   calibration was seen to end well at 320 MHz;
//! - he warns of one that does not end, and goes on. Ours ends the start.
//!
//! SOURCE: ESP_IDF_B30AD8BA_S31_OCODE; HW_S31_BIAS_REFERENCE_20261225.

#[cfg(test)]
extern crate std;

use core::ops::RangeInclusive;

use oer_ip_espressif_i2c_ana_mst_block::{
    Fault, FieldValue, Master, read_field, space::Request, write_field,
};
use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_values_bounded::Length;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_mem_block::bias::{
    BG_O_DONE_FLAG, CODE, EXT_CODE, IR_FORCE_CODE, IR_RESETB, O_DONE_FLAG,
};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_mem_block::routed_field;
pub use oer_soc_espressif_esp32s31_knowledge::bias::BiasCode;
use oer_soc_espressif_family_boot::wait::{Boot, BootDeadline, BootWait, WaitFailure};

/// The most calibrations that a start makes.
pub const TRIES: usize = 3;

/// The codes of a search that ended where it began, at 128: what was seen, 127 to 129, with
/// one on either side. A wider band could refuse a chip whose own code lies there.
///
/// SOURCE: HW_S31_BIAS_REFERENCE_20261225.
const FAILED: RangeInclusive<u8> = 126..=130;

/// The waits, each under the boot's deadline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Waits {
    /// A command of the analog bus, and the bus's idle before it.
    pub bus: BootWait,
    /// A calibration, from its reset's end to both flags.
    pub calibration: BootWait,
}

/// The code that the reference has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Taken {
    /// The maker's, forced.
    Maker(BiasCode),
    /// The calibration's own.
    Own {
        /// The code.
        code: BiasCode,
        /// How many calibrations this start made.
        calibrations: Length<TRIES>,
    },
}

/// Why the reference is not set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BiasFailure {
    /// A transaction of the bus did not end.
    Bus(Fault<WaitFailure>),
    /// A calibration did not end.
    Calibration(WaitFailure),
    /// The last calibration too ended where its search begins.
    Stuck(BiasCode),
}

impl From<Fault<WaitFailure>> for BiasFailure {
    fn from(fault: Fault<WaitFailure>) -> Self {
        Self::Bus(fault)
    }
}

/// `field` on its routed byte; the block's host is a fact of the bus.
macro_rules! routed {
    ($field:expr) => {
        const {
            match routed_field($field) {
                Some(field) => field,
                None => panic!("a host serves the reference's block"),
            }
        }
    };
}

/// The one-bit `field` as `$code`.
macro_rules! bit {
    ($field:expr, $code:literal) => {
        const {
            match routed!($field).place($code) {
                Some(value) => value,
                None => panic!("the field holds a bit"),
            }
        }
    };
}

#[cfg(test)]
mod tests;

/// Give the reference `maker`'s code, or see that its own calibration did not fail.
///
/// # Errors
///
/// [`BiasFailure`]: no later step of a start may rest on the reference then.
pub fn take<P: Placement, C: Clock<Boot> + ?Sized>(
    mut master: Master<'_, P>,
    maker: Option<BiasCode>,
    waits: Waits,
    deadline: &BootDeadline<'_, C>,
) -> Result<Taken, BiasFailure> {
    let bus = deadline.bounded(waits.bus);
    if let Some(code) = maker {
        // The field is the whole byte.
        let external: FieldValue<Request> = routed!(EXT_CODE).value_in(code.get());
        write_field(master.renew(), external, bus)?;
        write_field(master, bit!(IR_FORCE_CODE, 1), bus)?;
        return Ok(Taken::Maker(code));
    }
    let mut calibrations = Length::constant::<0>();
    loop {
        let code = BiasCode::new(read_field(master.renew(), routed!(CODE), bus)?);
        if !FAILED.contains(&code.get()) {
            return Ok(Taken::Own { code, calibrations });
        }
        if calibrations.get() == TRIES {
            return Err(BiasFailure::Stuck(code));
        }
        calibrate(master.renew(), waits, deadline)?;
        calibrations = calibrations.increment();
    }
}

/// Run the reference's calibration anew, to both its flags. The reset is let go right behind
/// its set: a chip held without the reference does not live.
fn calibrate<P: Placement, C: Clock<Boot> + ?Sized>(
    mut master: Master<'_, P>,
    waits: Waits,
    deadline: &BootDeadline<'_, C>,
) -> Result<(), BiasFailure> {
    let bus = deadline.bounded(waits.bus);
    write_field(master.renew(), bit!(IR_RESETB, 0), bus)?;
    write_field(master.renew(), bit!(IR_RESETB, 1), bus)?;
    let flags = deadline.poll(waits.calibration, || {
        for flag in [routed!(O_DONE_FLAG), routed!(BG_O_DONE_FLAG)] {
            match read_field(master.renew(), flag, bus) {
                Ok(1) => {}
                Ok(_) => return None,
                Err(fault) => return Some(Err(fault)),
            }
        }
        Some(Ok(()))
    });
    Ok(flags.map_err(BiasFailure::Calibration)??)
}
