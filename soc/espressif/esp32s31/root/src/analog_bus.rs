//! The analog bus: the chip's analog I2C master (the unit `ip/espressif/i2c-ana-mst`) with the command memory beside it
//! (`I2C_ANA_MST_MEM`), one device below every user of the analog register space.
//!
//! One device, [`AnalogBus`], over the PAC's `AnalogBusPeripherals`
//! partition, serves the bootstrap and the radio: each image's composition
//! holds it and lends it. The bus has no switch of its own: its master's
//! clock (the gate `MODEM_LPCON.CLK_CONF.CLK_I2C_MST_EN` and the select
//! `MODEM_SYSCON.CLK_CONF.CLK_I2C_MST_SEL_160M`) lies in two other blocks'
//! words, whose writers hold it on while the bus is lent: each gives the value that
//! opens the bus.

use oer_ip_espressif_i2c_ana_mst_block::{
    self as transport, BbpllCalMode, Master, clocks,
    registers::Transport,
    space::{Address, Host},
};
use oer_ip_espressif_i2c_ana_mst_mem_block::{
    self as commands, Command, Slot, registers::CommandMemory,
};
use oer_portable_machine_mmio::{At, Placement, Shut, StandsOn};
use oer_soc_espressif_esp32s31_ip_analog_routes_block::Placed;
use oer_soc_espressif_esp32s31_pac::instances;

/// The analog bus: its master and its command memory, one device of the
/// partition the root's claim makes. The master is shut behind its clock's gate: its
/// holder opens the bus with what shows the clock on ([`AnalogBus::opened`]).
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct AnalogBus<P: Placement = Placed, R: Placement = At<instances::I2cAnaMstMem>> {
    master: Shut<Transport<P>, clocks::Master>,
    command_memory: CommandMemory<R>,
}

impl<P: Placement, R: Placement> AnalogBus<P, R> {
    /// The bus of its two parts. No MMIO.
    pub const fn new(
        master: Shut<Transport<P>, clocks::Master>,
        command_memory: CommandMemory<R>,
    ) -> Self {
        Self {
            master,
            command_memory,
        }
    }

    /// Its two parts again. No MMIO.
    pub fn into_parts(self) -> (Shut<Transport<P>, clocks::Master>, CommandMemory<R>) {
        (self.master, self.command_memory)
    }

    /// The bus, as long as `clock`, which shows its master's clock on, is borrowed. Behind the shut gate a store is lost
    /// and a load answers with no value of the word
    /// (HW_S31_ANALOG_MASTER_LOSES_A_STORE_BEHIND_ITS_GATE_20261229). Nothing is written.
    ///
    /// ```compile_fail,E0308
    /// use oer_soc_espressif_esp32s31_root::analog_bus::AnalogBus;
    /// fn behind_a_shut_gate(bus: &mut AnalogBus) {
    ///     let _open = bus.opened(&());
    /// }
    /// ```
    #[inline(always)]
    pub const fn opened<'c, C>(&'c mut self, clock: &'c C) -> OpenBus<'c, P, R>
    where
        P: StandsOn<clocks::Master, C>,
    {
        OpenBus {
            master: self.master.lent(clock),
            command_memory: &mut self.command_memory,
        }
    }
}

/// The analog bus with its master's clock on. Its holder lends the master to one
/// transaction at a time ([`OpenBus::master`]) and calls the master's
/// set-up atoms on it.
pub struct OpenBus<'c, P: Placement = Placed, R: Placement = At<instances::I2cAnaMstMem>> {
    master: &'c mut Transport<P>,
    command_memory: &'c mut CommandMemory<R>,
}

impl<'c, P: Placement, R: Placement> OpenBus<'c, P, R> {
    /// Lend the master to one transaction.
    pub const fn master(&mut self) -> Master<'_, P> {
        Master::new(self.master)
    }

    /// The master, for as long as the bus is open.
    pub const fn into_master(self) -> Master<'c, P> {
        Master::new(self.master)
    }

    /// Sample the busy bit of one host once.
    pub fn is_busy(&self, host: Host) -> bool {
        transport::is_busy(self.master, host)
    }

    /// Pulse one host's master reset: its start-or-reset bit alone.
    pub fn pulse_master_reset(&mut self, host: Host) {
        transport::pulse_master_reset(self.master, host);
    }

    /// Apply all six timing RMWs of complete rev0 ROM `phy_i2c_clk_sel` in
    /// order.
    pub fn configure_clock_selection(&mut self) {
        transport::configure_clock_selection(self.master);
    }

    /// Select register mode two, then enable it with a separate fresh RMW
    /// (complete rev0 ROM `phy_i2cmst_reg_init`).
    pub fn configure_master_registers(&mut self) {
        transport::configure_master_registers(self.master);
    }

    /// Select one of the two complete-ROM BBPLL calibration encodings.
    pub fn set_bbpll_calibration(&mut self, mode: BbpllCalMode) {
        transport::set_bbpll_calibration(self.master, mode);
    }

    /// `phy_i2c_master_cmd_mem_init`: every slot of the command memory, in
    /// slot order, holds the entry `entry` gives for it.
    pub fn load_command_memory(&mut self, entry: impl Fn(Slot) -> (Address, u8)) {
        commands::load(self.command_memory, |slot| {
            let (address, value) = entry(slot);
            command(address, value)
        });
    }

    /// One slot of the command memory holds `address` and `value`: the
    /// slot's one write.
    pub fn write_command_slot(&mut self, slot: Slot, address: Address, value: u8) {
        commands::store(self.command_memory, slot, command(address, value));
    }
}

/// The command that writes `value` to `address`.
const fn command(address: Address, value: u8) -> Command {
    Command {
        block: address.block(),
        register: address.index(),
        value,
    }
}
