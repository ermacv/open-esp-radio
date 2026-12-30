#![no_std]
#![forbid(unsafe_code)]

//! The analog I2C master (`I2C_ANA_MST`) and its command memory: the bus of
//! the analog register space, a device below every user of that space.
//!
//! One device, [`AnalogBus`], over the PAC's `AnalogBusPeripherals`
//! partition, serves the bootstrap and the radio: each image's composition
//! holds it and lends it. The bus has no switch of its own: its master's
//! clock (the gate `MODEM_LPCON.CLK_CONF.CLK_I2C_MST_EN` and the select
//! `MODEM_SYSCON.CLK_CONF.CLK_I2C_MST_SEL_160M`) lies in two other blocks'
//! words, whose writers hold it on while the bus is lent: each gives the value that
//! opens the bus.
//!
//! A transaction is a plain function lent the master by `&mut`, generic over
//! its placement, that runs to its end: a byte read, a byte write, a field
//! read, a field write (read, replace, write), and the command memory's load.
//! Each wait is a copy of the [`Wait`] its caller gives by value, counted
//! from its own start: a command waits for its host to be idle before its
//! start and for its completion, so a byte is two waits and a field write,
//! a read and a write, four. No wait draws on the time of another.
//!
//! The bus carries bytes and fields; what they mean is its users'. An address
//! is routed by construction: a [`Request`] is made in a const item by
//! [`routed`] or [`routed_field`], which refuse a block no host serves.

#[cfg(test)]
extern crate std;

use oer_portable_bus_byte_registers::ByteField;
/// A field's value on its routed byte: what a field write takes.
pub use oer_portable_bus_byte_registers::FieldValue;
use oer_portable_machine_mmio::{At, Placement, Shut, StandsOn};
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::U32;
/// A byte the normal profile routes: its route and its index.
pub use oer_soc_espressif_esp32s31_pac::analog_i2c::Request;
/// What [`OpenBus::set_bbpll_calibration`] selects.
pub use oer_soc_espressif_esp32s31_pac::i2c_ana_mst::ana_conf0::BbpllCalMode;
/// What the master stands on.
pub use oer_soc_espressif_esp32s31_pac::i2c_ana_mst::clocks;
use oer_soc_espressif_esp32s31_pac::{
    analog_i2c::{Address, Field, Host, Profile, Route},
    i2c_ana_mst::{I2cAnaMst, dictionaries::ReadWrite},
    i2c_ana_mst_mem::{PhyI2cCommandRam, command_memory},
    instances,
};

use oer_portable_time_contracts_settle::Wait;

/// The analog bus's master's place in the chip: its instance's base.
pub type Placed = At<instances::I2cAnaMst>;

/// The master lent to one transaction by its owner: the transaction takes the
/// lend by value, so the lend ends with it.
pub struct Master<'a, P: Placement>(&'a mut I2cAnaMst<P>);

impl<'a, P: Placement> Master<'a, P> {
    /// Lend `master` to one transaction.
    #[cfg(test)]
    pub(crate) const fn new(master: &'a mut I2cAnaMst<P>) -> Self {
        Self(master)
    }

    /// Lend the master again to one transaction, while this lend lasts.
    pub const fn renew(&mut self) -> Master<'_, P> {
        Master(self.0)
    }
}

/// The analog bus: its master and its command memory, one device of the
/// partition the root's claim makes. The master is shut behind its clock's gate: its
/// holder opens the bus with what shows the clock on ([`AnalogBus::opened`]).
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct AnalogBus<P: Placement = Placed, R: Placement = At<instances::I2cAnaMstMem>> {
    master: Shut<I2cAnaMst<P>, clocks::Master>,
    command_memory: PhyI2cCommandRam<R>,
}

impl<P: Placement, R: Placement> AnalogBus<P, R> {
    /// The bus of its two parts. No MMIO.
    pub const fn new(
        master: Shut<I2cAnaMst<P>, clocks::Master>,
        command_memory: PhyI2cCommandRam<R>,
    ) -> Self {
        Self {
            master,
            command_memory,
        }
    }

    /// Its two parts again. No MMIO.
    pub fn into_parts(self) -> (Shut<I2cAnaMst<P>, clocks::Master>, PhyI2cCommandRam<R>) {
        (self.master, self.command_memory)
    }

    /// The bus, as long as `clock`, which shows its master's clock on, is borrowed. Behind the shut gate a store is lost
    /// and a load answers with no value of the word
    /// (HW_S31_ANALOG_MASTER_LOSES_A_STORE_BEHIND_ITS_GATE_20261229). Nothing is written.
    ///
    /// ```compile_fail,E0277
    /// use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus;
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
    master: &'c mut I2cAnaMst<P>,
    command_memory: &'c mut PhyI2cCommandRam<R>,
}

impl<'c, P: Placement, R: Placement> OpenBus<'c, P, R> {
    /// Lend the master to one transaction.
    pub const fn master(&mut self) -> Master<'_, P> {
        Master(self.master)
    }

    /// The master, for as long as the bus is open.
    pub const fn into_master(self) -> Master<'c, P> {
        Master(self.master)
    }

    /// Sample the busy bit of one host once.
    pub fn is_busy(&self, host: Host) -> bool {
        is_busy(self.master, host)
    }

    /// Pulse one host's master reset: its start-or-reset bit alone.
    pub fn pulse_master_reset(&mut self, host: Host) {
        pulse_master_reset(self.master, host);
    }

    /// Apply all six timing RMWs of complete rev0 ROM `phy_i2c_clk_sel` in
    /// order.
    pub fn configure_clock_selection(&mut self) {
        configure_clock_selection(self.master);
    }

    /// Select register mode two, then enable it with a separate fresh RMW
    /// (complete rev0 ROM `phy_i2cmst_reg_init`).
    pub fn configure_master_registers(&mut self) {
        configure_master_registers(self.master);
    }

    /// Select one of the two complete-ROM BBPLL calibration encodings.
    pub fn set_bbpll_calibration(&mut self, mode: BbpllCalMode) {
        set_bbpll_calibration(self.master, mode);
    }

    /// `phy_i2c_master_cmd_mem_init`: every slot of the command memory, in
    /// slot order, holds the entry `entry` gives for it.
    pub fn load_command_memory(
        &mut self,
        entry: impl Fn(Index<{ command_memory::COUNT }>) -> (Address, u8),
    ) {
        load_command_memory(self.command_memory, entry);
    }

    /// One slot of the command memory holds `address` and `value`: the
    /// slot's one write.
    pub fn write_command_slot(
        &mut self,
        slot: Index<{ command_memory::COUNT }>,
        address: Address,
        value: u8,
    ) {
        write_command_slot(self.command_memory, slot, address, value);
    }
}

/// The byte `address` as the normal profile routes it, when a host serves
/// its block: build it in a const item, which then refuses an unrouted block.
pub const fn routed(address: Address) -> Option<Request> {
    Request::from_address(Profile::LibphyNormal, address)
}

/// `field` on its routed byte, when a host serves its block: build it in a
/// const item, which then refuses an unrouted block. The field keeps its
/// values: a field of a dictionary places that dictionary's values on the
/// routed byte as it does on its own.
pub const fn routed_field<V>(field: Field<V>) -> Option<ByteField<Request, V>> {
    match routed(field.address()) {
        Some(byte) => Some(field.with_address(byte)),
        None => None,
    }
}

/// A transaction that did not end: the byte it stopped at and its wait's
/// exhaustion. The command it had published, if any, may still run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fault<E> {
    pub address: Address,
    pub exhausted: E,
}

/// `phy_chip_i2c_readReg`: one byte, a transaction of its own.
///
/// # Errors
///
/// The command did not complete within its wait.
pub fn read_byte<P: Placement, W: Wait>(
    master: Master<'_, P>,
    byte: Request,
    wait: W,
) -> Result<u8, Fault<W::Exhausted>> {
    read(master.0, byte, wait)
}

/// `phy_chip_i2c_writeReg`: one byte, a transaction of its own.
///
/// # Errors
///
/// The host was not idle within a wait before the start, or the command did
/// not complete within its own.
pub fn write_byte<P: Placement, W: Wait>(
    master: Master<'_, P>,
    byte: Request,
    value: u8,
    wait: W,
) -> Result<(), Fault<W::Exhausted>> {
    write(master.0, byte, value, wait)
}

/// `phy_i2c_readReg_Mask`: the byte read, the field's value extracted.
///
/// # Errors
///
/// As [`read_byte`].
pub fn read_field<P: Placement, W: Wait, V>(
    master: Master<'_, P>,
    field: ByteField<Request, V>,
    wait: W,
) -> Result<u8, Fault<W::Exhausted>> {
    read(master.0, field.address(), wait).map(|byte| field.extract(byte))
}

/// `phy_i2c_writeReg_Mask`: one transaction over two commands, the byte
/// read, its field replaced by `value` and every other lane kept, the byte
/// written; each of the four waits a copy of `wait`.
///
/// SOURCE: rev0 ROM `phy_i2c_writeReg_Mask` (0x2f82a3a8) calls
/// `phy_chip_i2c_readReg` and then tail-calls `phy_chip_i2c_writeReg`: each
/// command waits for its host in its own leaf.
///
/// # Errors
///
/// A wait of either command ran out: no write was published if it was the
/// read's.
pub fn write_field<P: Placement, W: Wait>(
    master: Master<'_, P>,
    value: FieldValue<Request>,
    wait: W,
) -> Result<(), Fault<W::Exhausted>> {
    let byte = value.address();
    let read = read(master.0, byte, wait)?;
    write(master.0, byte, value.apply(read), wait)
}

/// One pair of the parallel write: a byte for each host, host zero's first.
/// The host of each is the parallel map's, not its block's route.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ParallelPair {
    pub host_0: (Address, u8),
    pub host_1: (Address, u8),
}

/// The retained wake's parallel writes (`phy_i2c_init2`'s
/// `phy_i2c_paral_write_num`): the parallel host map, then each pair as
/// `phy_i2c_paral_write` writes it, both commands published, then a wait
/// for host zero's idle and one for host one's, each a copy of `wait`; the
/// normal host map again at the end, whatever the end.
///
/// SOURCE: ROM_REV0_PHY_I2C_PARAL_WRITE (rev0 ROM `phy_i2c_paral_write`,
/// 0x2f82a150): both host words stored, without the start-or-reset bit,
/// then host zero's busy bit polled, then host one's; it waits
/// nowhere before the start. BLOB_LIBPHY_PHY_I2C_INIT2_20260907 (the
/// parallel map and its restore). The restore after a failed wait is ours:
/// the vendor's loop has no failure.
///
/// # Errors
///
/// A wait ran out: the byte of the host it waited for. The pairs after it
/// were not published; the normal map was restored.
pub fn write_parallel_pairs<P: Placement, W: Wait>(
    master: Master<'_, P>,
    pairs: impl IntoIterator<Item = ParallelPair>,
    wait: W,
) -> Result<(), Fault<W::Exhausted>> {
    select_parallel_host_map(master.0);
    let written = write_pairs(master.0, pairs, wait);
    configure_host_map(master.0);
    written
}

fn write_pairs<P: Placement, W: Wait>(
    master: &mut I2cAnaMst<P>,
    pairs: impl IntoIterator<Item = ParallelPair>,
    wait: W,
) -> Result<(), Fault<W::Exhausted>> {
    for ParallelPair { host_0, host_1 } in pairs {
        publish_parallel_write(master, Host::Host0, host_0.0, host_0.1);
        publish_parallel_write(master, Host::Host1, host_1.0, host_1.1);
        for (host, address) in [(Host::Host0, host_0.0), (Host::Host1, host_1.0)] {
            wait.until_idle(|| !is_busy(master, host))
                .map_err(|exhausted| Fault { address, exhausted })?;
        }
    }
    Ok(())
}

/// `phy_i2c_master_cmd_mem_init`: every slot of the command memory, in slot
/// order, holds the entry `entry` gives for it. The entries are the user's.
///
/// SOURCE: BLOB_LIBPHY_PHY_I2C (`phy_i2c_master_cmd_mem_init`).
pub(crate) fn load_command_memory<P: Placement>(
    command_ram: &mut PhyI2cCommandRam<P>,
    entry: impl Fn(Index<{ command_memory::COUNT }>) -> (Address, u8),
) {
    for slot in Index::every() {
        let (address, value) = entry(slot);
        write_command_slot(command_ram, slot, address, value);
    }
}

/// One slot of the command memory: its block, register and byte in one
/// write.
pub(crate) fn write_command_slot<P: Placement>(
    command_ram: &mut PhyI2cCommandRam<P>,
    slot: Index<{ command_memory::COUNT }>,
    address: Address,
    value: u8,
) {
    command_ram.write_command_memory(slot, |w| {
        w.set_block(address.block())
            .set_register(address.index())
            .set_data(value);
    });
}

/// One read: the host map, the read mask, the command, the wait for its
/// completion, the data, as the ROM's leaf and its wrapper make it.
fn read<P: Placement, W: Wait>(
    master: &mut I2cAnaMst<P>,
    byte: Request,
    wait: W,
) -> Result<u8, Fault<W::Exhausted>> {
    let route = byte.route();
    let fault = |exhausted| Fault {
        address: byte.address(),
        exhausted,
    };
    // No wait before the start, as the ROM's: `phy_chip_i2c_readReg_org`
    // (rev0 ROM, 0x2f829ffa) publishes the read mask and the command at once
    // and polls only after the start.
    // SOURCE: BX12_S31_I2C_HOST_PUBLICATION_20261027
    // (`soc/espressif/esp32s31/registers/evidence/bx-irq-123-131.toml`): read-org
    // complete, the command published at +0x22, the busy poll at
    // +0x24..+0x2a, the data at +0x2e..+0x32. Its wrapper
    // (`phy_chip_i2c_readReg`) calls `phy_i2c_enter_critical` (a single
    // `ret`), `phy_get_i2c_read_mask_new` (a constant table) and
    // `phy_get_i2c_hostid_new` (one read-modify-write of `ANA_CONF2`, the
    // host map below), and waits nowhere before the start.
    configure_host_map(master);
    publish_read_mask(master, route);
    publish_command(master, route.host, byte.address(), 0, ReadWrite::Read);
    // The command's first observation is its wait's first attempt.
    wait.until_idle(|| !is_busy(master, route.host))
        .map_err(fault)?;
    Ok(data(master, route.host))
}

/// One write: the host map, the wait for an idle host before the start,
/// the command, the wait for its completion. The read mask is kept, as the
/// vendor leaf keeps it.
///
/// SOURCE: rev0 ROM `phy_chip_i2c_writeReg` (0x2f82a30e) waits for the
/// host's idle before it publishes the command and after.
/// BX12_S31_I2C_HOST_PUBLICATION_20261027
/// (`soc/espressif/esp32s31/registers/evidence/bx-irq-123-131.toml`): the command
/// published at +0x4c, the busy poll at +0x4e..+0x54; the leaf's calls
/// through its function table (before the start and its tail call) are
/// what that record leaves unresolved, and none is made here. The tree
/// names two of the wrappers' table calls: the PHY-I2C critical-section
/// callbacks are a single `ret` in the final image and are left out on
/// purpose (`soc/espressif/esp32s31/drivers/radio/phy/src/channel.rs:5-7`,
/// `soc/espressif/esp32s31/drivers/radio/phy/src/target_port/radio_lifecycle.rs:44-47`). That they are the
/// slots called before the start and at the tail is read from their order,
/// not recorded.
fn write<P: Placement, W: Wait>(
    master: &mut I2cAnaMst<P>,
    byte: Request,
    value: u8,
    wait: W,
) -> Result<(), Fault<W::Exhausted>> {
    let host = byte.route().host;
    let fault = |exhausted| Fault {
        address: byte.address(),
        exhausted,
    };
    // The host map first: the wrapper (`phy_chip_i2c_writeReg`) calls
    // `phy_get_i2c_hostid_new` before its leaf, which then waits for the
    // host.
    configure_host_map(master);
    wait.until_idle(|| !is_busy(master, host)).map_err(fault)?;
    publish_command(master, host, byte.address(), value, ReadWrite::Write);
    wait.until_idle(|| !is_busy(master, host)).map_err(fault)
}

/// Sample the busy bit of one host once.
pub(crate) fn is_busy<P: Placement>(master: &I2cAnaMst<P>, host: Host) -> bool {
    match host {
        Host::Host0 => master.read_i2c0_ctrl().i2c0_busy(),
        Host::Host1 => master.read_i2c1_ctrl().i2c1_busy(),
    }
}

/// The data field of one host's control word, once.
pub(crate) fn data<P: Placement>(master: &I2cAnaMst<P>, host: Host) -> u8 {
    match host {
        Host::Host0 => master.read_i2c0_ctrl().data(),
        Host::Host1 => master.read_i2c1_ctrl().data(),
    }
}

/// Install the complete reviewed PHY-I²C host map with one fresh RMW.
pub(crate) fn configure_host_map<P: Placement>(master: &mut I2cAnaMst<P>) {
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_ana_conf2(|w| {
        w.clear_bbtop_mst0_select()
            .clear_txrf_mst0_select()
            .clear_sdm_mst0_select()
            .clear_rfpll_mst0_select()
            .clear_bias_mst0_select()
            .set_bbpll_mst0_select()
            .clear_ulp_bod_mst0_select()
            .set_bits_11_12_opaque(U32::constant::<3>())
            .set_saradc_mst0_select()
            .set_bits_14_16_opaque(U32::constant::<7>())
            .set_dig_reg_mst0_select();
    });
}

/// Select the parallel host map of the retained-wake stage two.
pub(crate) fn select_parallel_host_map<P: Placement>(master: &mut I2cAnaMst<P>) {
    // SOURCE: BLOB_LIBPHY_PHY_I2C_INIT2_20260907, S31_ESP_PACS_SVD.
    master.modify_ana_conf2(|w| {
        w.clear_bbtop_mst0_select()
            .set_txrf_mst0_select()
            .clear_sdm_mst0_select()
            .set_rfpll_mst0_select()
            .clear_bias_mst0_select()
            .clear_bbpll_mst0_select()
            .clear_ulp_bod_mst0_select()
            .set_bits_11_12_opaque(U32::constant::<0>())
            .clear_saradc_mst0_select()
            .set_bits_14_16_opaque(U32::constant::<0>())
            .clear_dig_reg_mst0_select();
    });
}

/// Publish the complete complemented read mask used by the vendor leaf.
pub(crate) fn publish_read_mask<P: Placement>(master: &mut I2cAnaMst<P>, block: Route) {
    // SOURCE: ROM_REV0_PHY_I2C, BLOB_LIBPHY_PHY_I2C. The field is the
    // complemented selection with `0xff` above it; the published word's top
    // byte is its fixed `0xff`.
    master.publish_phy_i2c_read_mask(U32::from_le_bytes(block.read_mask_octets()));
}

/// Publish one complete host command in the reviewed vendor order.
pub(crate) fn publish_command<P: Placement>(
    master: &mut I2cAnaMst<P>,
    host: Host,
    address: Address,
    value: u8,
    direction: ReadWrite,
) {
    match host {
        Host::Host0 => master.write_i2c0_ctrl(|w| {
            w.set_slave_addr(address.block())
                .set_slave_reg_addr(address.index())
                .set_data(value)
                .set_read_write(direction)
                .set_start_or_reset();
        }),
        Host::Host1 => master.write_i2c1_ctrl(|w| {
            w.set_slave_addr(address.block())
                .set_slave_reg_addr(address.index())
                .set_data(value)
                .set_read_write(direction)
                .set_start_or_reset();
        }),
    }
}

/// Publish one host's write of the parallel map: the word without its
/// start-or-reset bit.
///
/// SOURCE: ROM_REV0_PHY_I2C_PARAL_WRITE (rev0 ROM `phy_i2c_paral_write` at
/// `0x2f82a150`, size `0x50`: each host word is its block, its register
/// and its byte ORed with `0x1000000`, the write bit, alone).
fn publish_parallel_write<P: Placement>(
    master: &mut I2cAnaMst<P>,
    host: Host,
    address: Address,
    value: u8,
) {
    match host {
        Host::Host0 => master.write_i2c0_ctrl(|w| {
            w.set_slave_addr(address.block())
                .set_slave_reg_addr(address.index())
                .set_data(value)
                .set_read_write(ReadWrite::Write);
        }),
        Host::Host1 => master.write_i2c1_ctrl(|w| {
            w.set_slave_addr(address.block())
                .set_slave_reg_addr(address.index())
                .set_data(value)
                .set_read_write(ReadWrite::Write);
        }),
    }
}

/// Pulse one host's master reset: its start-or-reset bit alone.
pub(crate) fn pulse_master_reset<P: Placement>(master: &mut I2cAnaMst<P>, host: Host) {
    match host {
        Host::Host0 => master.write_i2c0_ctrl(|w| {
            w.set_start_or_reset();
        }),
        Host::Host1 => master.write_i2c1_ctrl(|w| {
            w.set_start_or_reset();
        }),
    }
}

/// Apply all six timing RMWs of complete rev0 ROM `phy_i2c_clk_sel` in
/// order.
pub(crate) fn configure_clock_selection<P: Placement>(master: &mut I2cAnaMst<P>) {
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_i2c0_ctrl1(|w| {
        w.set_i2c0_sda_side_guard(U32::constant::<0x2>());
    });
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_i2c0_ctrl1(|w| {
        w.set_i2c0_scl_pulse_dur(U32::constant::<0x4>());
    });
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_i2c1_ctrl1(|w| {
        w.set_i2c1_sda_side_guard(U32::constant::<0x2>());
    });
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_i2c1_ctrl1(|w| {
        w.set_i2c1_scl_pulse_dur(U32::constant::<0x4>());
    });
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_hw_i2c_ctrl(|w| {
        w.set_hw_i2c_sda_side_guard(U32::constant::<0x2>());
    });
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_hw_i2c_ctrl(|w| {
        w.set_hw_i2c_scl_pulse_dur(U32::constant::<0x4>());
    });
}

/// Select register mode two, then enable it with a separate fresh RMW
/// (complete rev0 ROM `phy_i2cmst_reg_init`).
pub(crate) fn configure_master_registers<P: Placement>(master: &mut I2cAnaMst<P>) {
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_ana_conf0(|w| {
        w.set_phy_register_mode(U32::constant::<2>());
    });
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_ana_conf0(|w| {
        w.set_phy_register_enable();
    });
}

/// Select one of the two complete-ROM BBPLL calibration encodings.
///
/// SOURCE: ROM_REV0_PHY_I2C, BLOB_LIBPHY_PHY_I2C.
pub(crate) fn set_bbpll_calibration<P: Placement>(master: &mut I2cAnaMst<P>, mode: BbpllCalMode) {
    master.modify_ana_conf0(|w| {
        w.set_bbpll_cal_mode(mode.into());
    });
}

#[cfg(test)]
mod tests;
