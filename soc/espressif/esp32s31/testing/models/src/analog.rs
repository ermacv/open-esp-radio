//! The analog bus of the chip in a test: its master at its place, the analog blocks behind it that answer otherwise
//! than as written, and the bus's view of a record. The master's model and the registers as written are the unit's
//! (`oer-ip-espressif-i2c-ana-mst-model`).

use alloc::vec::Vec;
use core::cell::Cell;

use oer_ip_espressif_i2c_ana_mst_block::space::Address;
use oer_ip_espressif_i2c_ana_mst_model::{
    self as model, AnalogAsWritten, AnalogSpace, Command, HostScript, OnTheBus,
};
use oer_portable_machine_model::{Access, Entry, EntryIndex, RunInstant, host_idle::HostIdle};
use oer_soc_espressif_esp32s31_pac::{analog_i2c, instances};

/// The chip's analog I2C master over the devices of `S`.
pub type AnalogMaster<S> = model::AnalogMaster<instances::I2cAnaMst, S>;

/// A master whose hosts read idle at once over registers that read as
/// written, zero before: the model of a run that does not script the
/// bus.
pub const fn idle_master() -> AnalogMaster<AnalogAsWritten> {
    AnalogMaster::new(
        HostScript::Idle(HostIdle::AtFirstRead),
        behind_the_sensor_s_power_on(),
    )
}

/// The command that `access` holds, where it reaches a control word of the chip's master.
pub fn command_of(access: &Access) -> Option<Command> {
    model::command_of::<instances::I2cAnaMst>(access)
}

/// The bus's level of a journal's `entries`, by the chip's master.
pub fn bus_view<M: Copy>(entries: &[Entry<M>]) -> Vec<(EntryIndex, Entry<OnTheBus<M>>)> {
    model::bus_view::<instances::I2cAnaMst, M>(entries)
}

/// Every register unwritten, reading zero, but the temperature sensor's
/// range, which reads what the reset of its analog side leaves: the
/// range of DAC 15 and the bit above it.
/// SOURCE: HW_S31_TSENS_RANGE_BEHIND_POWER_ON_20261225.
pub const fn behind_the_sensor_s_power_on() -> AnalogAsWritten {
    with_the_sensor_at(0x2f)
}

/// Every register unwritten, reading zero, but the temperature sensor's
/// range, which reads `byte`: a sensor that an earlier reading left in
/// another range.
pub const fn with_the_sensor_at(byte: u8) -> AnalogAsWritten {
    AnalogAsWritten::but_for(
        analog_i2c::saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC.address(),
        byte,
        0,
    )
}

/// What the SDM's sample reads once the analog supply has settled, by the reading of the ROM that waits
/// for it and not of the driver.
///
/// SOURCE: ROM_REV0_PHY_WAIT_I2C_SDM_STABLE.
pub const SDM_STABLE: u8 = 0x5b;

/// The registers of `space` behind the analog supply: the SDM's sample reads stable once the supply has
/// settled, and another value before; every other register is `space`'s.
///
/// Its command is the supply switched on ([`AnalogSpace::supplied`]). No source says how long it takes to
/// settle, so every length is made up for a test; the ROM gives up behind 9 999 us.
#[derive(Debug)]
pub struct BehindTheSupply<S> {
    space: S,
    settled: HostIdle,
    /// When the supply was last switched on; none before the first.
    since: Cell<Option<RunInstant>>,
    /// The reads of the sample.
    samples: Cell<u32>,
}

impl<S> BehindTheSupply<S> {
    /// `space`, the supply settled as `settled` says.
    pub const fn new(settled: HostIdle, space: S) -> Self {
        Self {
            space,
            settled,
            since: Cell::new(None),
            samples: Cell::new(0),
        }
    }

    /// `space` behind a supply that settled before the run.
    pub const fn settled(space: S) -> Self {
        Self::new(HostIdle::AtFirstRead, space)
    }

    /// The registers behind the supply.
    pub const fn space(&self) -> &S {
        &self.space
    }

    /// The reads of the SDM's sample.
    pub fn samples(&self) -> u32 {
        self.samples.get()
    }
}

impl<S: AnalogSpace> AnalogSpace for BehindTheSupply<S> {
    fn written(&self, address: Address, byte: u8, now: RunInstant) {
        self.space.written(address, byte, now);
    }

    fn answer(&self, address: Address, now: RunInstant) -> u8 {
        if address != analog_i2c::sdm::update_enable::UPDATE_ENABLE.address() {
            return self.space.answer(address, now);
        }
        self.samples.set(self.samples.get().saturating_add(1));
        if self.settled.idle(now, self.since.get()) {
            SDM_STABLE
        } else {
            !SDM_STABLE
        }
    }

    fn supplied(&self, now: RunInstant) {
        self.since.set(Some(now));
        self.space.supplied(now);
    }
}

/// The registers of `space` with the RFPLL's charge pump among them: the status's lock bit reads as
/// `lock` says, a command being a write of the calibration's byte, whose last one before the lock's poll
/// is the pulse's rise; every other bit and register is `space`'s.
///
/// No source says how long a calibration takes, so every length is made up for a test; the ROM looks a
/// hundred times, 20 us apart, and goes on without the lock.
///
/// SOURCE: rev0 ROM `phy_rfpll_chgp_cal`.
#[derive(Debug)]
pub struct ChargePump<S> {
    space: S,
    lock: HostIdle,
    /// When the calibration's byte was last written; none before the first.
    pulsed: Cell<Option<RunInstant>>,
    /// The reads of the status.
    status_reads: Cell<u32>,
}

impl<S> ChargePump<S> {
    /// `space`, the pump locked as `lock` says.
    pub const fn new(lock: HostIdle, space: S) -> Self {
        Self {
            space,
            lock,
            pulsed: Cell::new(None),
            status_reads: Cell::new(0),
        }
    }

    /// The registers with the pump among them.
    pub const fn space(&self) -> &S {
        &self.space
    }

    /// The reads of the status.
    pub fn status_reads(&self) -> u32 {
        self.status_reads.get()
    }
}

impl<S: AnalogSpace> AnalogSpace for ChargePump<S> {
    fn written(&self, address: Address, byte: u8, now: RunInstant) {
        if address == analog_i2c::rfpll::charge_pump_calibration_enable::ADDRESS {
            self.pulsed.set(Some(now));
        }
        self.space.written(address, byte, now);
    }

    fn answer(&self, address: Address, now: RunInstant) -> u8 {
        use analog_i2c::rfpll::charge_pump_lock_status::{ADDRESS, CHARGE_PUMP_LOCK_STATUS};
        let byte = self.space.answer(address, now);
        if address != ADDRESS {
            return byte;
        }
        self.status_reads
            .set(self.status_reads.get().saturating_add(1));
        let locked = self.lock.idle(now, self.pulsed.get());
        CHARGE_PUMP_LOCK_STATUS
            .place(u8::from(locked))
            .map_or(byte, |lock| lock.apply(byte))
    }

    fn supplied(&self, now: RunInstant) {
        self.space.supplied(now);
    }
}
