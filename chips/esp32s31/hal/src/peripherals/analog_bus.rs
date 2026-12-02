//! The analog I2C master (`I2C_ANA_MST`) and its command memory: the bus of
//! the analog register space, a device below every user of that space (the
//! boot's brownout threshold, the PHY).
//!
//! A transaction is a plain function lent the master by `&mut`, generic over
//! its placement, that runs to its end: a byte read, a byte write, a field
//! read, a field write (read, replace, write), and the command memory's load.
//! Every wait of a transaction lies in one window of the [`Wait`] its caller
//! gives by value and the transaction opens, so a window serves one
//! transaction by construction. A byte is a transaction of its own; a field
//! write is one transaction over its two commands.
//!
//! The bus carries bytes and fields; what they mean is its users'. An address
//! is routed by construction: a [`Request`] is made in a const item by
//! [`routed`] or [`routed_field`], which refuse a block no host serves.
#![forbid(unsafe_code)]

/// A byte the normal profile routes: its route and its index.
pub use oer_chips_esp32s31_pac::analog_i2c::Request;
use oer_chips_esp32s31_pac::{
    Bits,
    analog_i2c::{Address, Field, Host, Profile, Route},
    i2c_ana_mst::{I2cAnaMst, dictionaries::ReadWrite},
    i2c_ana_mst_mem::{PhyI2cCommandRam, command_memory},
};
use oer_chips_family_boot::{
    drivers::brownout::ThresholdBus,
    wait::{BootWindow, Opening, WaitFailure},
};
use oer_chips_family_registers_analog_i2c::{AnalogField, FieldValue};
use oer_portable_bounded::Index;
use oer_portable_clock::Clock;
use oer_portable_mmio::Placement;
use oer_portable_settle::{Settle, SettleCounter, Started, Unsettled};

/// The master lent to one transaction by its owner (the boot, the PHY): the
/// transaction takes the lend by value, so the lend ends with it.
pub struct Master<'a, P: Placement>(&'a mut I2cAnaMst<P>);

impl<'a, P: Placement> Master<'a, P> {
    /// Lend `master` to one transaction.
    pub(crate) const fn new(master: &'a mut I2cAnaMst<P>) -> Self {
        Self(master)
    }
}

/// The byte `address` as the normal profile routes it, when a host serves
/// its block: build it in a const item, which then refuses an unrouted block.
pub const fn routed(address: Address) -> Option<Request> {
    Request::from_address(Profile::LibphyNormal, address)
}

/// `field` on its routed byte, when a host serves its block: build it in a
/// const item, which then refuses an unrouted block.
pub const fn routed_field(field: Field) -> Option<AnalogField<Request>> {
    let (msb, lsb) = field.bit_range();
    match routed(field.address()) {
        Some(byte) => AnalogField::new(byte, msb, lsb),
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

/// A wait a transaction's caller gives by value, which the transaction opens
/// once: every wait of the transaction then draws on its one window.
pub trait Wait {
    /// How the window ran out.
    type Exhausted;
    /// The opened window.
    type Window: Window<Exhausted = Self::Exhausted>;
    /// Open the window and lend it to `body`.
    fn open<R>(self, body: impl FnOnce(&mut Self::Window) -> R) -> R;
}

/// An opened window: the samples of a host's busy bit until it is idle, each
/// an attempt of the window.
pub trait Window {
    /// How the window ran out.
    type Exhausted;
    /// Sample until `idle`; a host busy at a transaction's start waits here.
    ///
    /// # Errors
    ///
    /// The window ran out before an idle sample.
    fn until_idle(&mut self, idle: impl FnMut() -> bool) -> Result<(), Self::Exhausted>;
    /// The first observation of a command just published, and the samples
    /// after it until `idle`.
    ///
    /// # Errors
    ///
    /// The window ran out before an idle sample.
    fn after_start(&mut self, idle: impl FnMut() -> bool) -> Result<(), Self::Exhausted>;
}

/// The PHY's wait: a named settle on the caller's counter.
impl<'counter, K: SettleCounter + ?Sized> Wait for Settle<'counter, K> {
    type Exhausted = Unsettled;
    type Window = Started<'counter, K>;
    fn open<R>(self, body: impl FnOnce(&mut Started<'counter, K>) -> R) -> R {
        self.begin(body)
    }
}

impl<K: SettleCounter + ?Sized> Window for Started<'_, K> {
    type Exhausted = Unsettled;
    fn until_idle(&mut self, mut idle: impl FnMut() -> bool) -> Result<(), Unsettled> {
        self.settle(|| idle().then_some(()))
    }
    /// A settle's attempt is a start with the first observation of its
    /// command: the observation runs in the start's attempt.
    ///
    /// SOURCE: the PHY's direct completion (`executor/wait/i2c.rs`), which
    /// always samples a published command once in the attempt that
    /// published it.
    fn after_start(&mut self, mut idle: impl FnMut() -> bool) -> Result<(), Unsettled> {
        if idle() {
            return Ok(());
        }
        self.until_idle(idle)
    }
}

/// The boot's wait: a named boot wait under the boot's deadline.
impl<'window, 'clock, C: Clock + ?Sized> Wait for Opening<'window, 'clock, C> {
    type Exhausted = WaitFailure;
    type Window = BootWindow<'window, 'clock, C>;
    fn open<R>(self, body: impl FnOnce(&mut BootWindow<'window, 'clock, C>) -> R) -> R {
        Opening::open(self, body)
    }
}

impl<C: Clock + ?Sized> Window for BootWindow<'_, '_, C> {
    type Exhausted = WaitFailure;
    fn until_idle(&mut self, mut idle: impl FnMut() -> bool) -> Result<(), WaitFailure> {
        self.poll(|| idle().then_some(()))
    }
    /// A boot window's attempt is one sample: the first observation of a
    /// published command is an attempt of its own.
    fn after_start(&mut self, idle: impl FnMut() -> bool) -> Result<(), WaitFailure> {
        self.until_idle(idle)
    }
}

/// The boot's threshold port: the bus writes the brownout field to its end
/// in the threshold's window.
impl<P: Placement> ThresholdBus for Master<'_, P> {
    type Value = FieldValue<Request>;
    type Fault = Fault<WaitFailure>;
    fn write_field<C: Clock + ?Sized>(
        &mut self,
        value: FieldValue<Request>,
        wait: Opening<'_, '_, C>,
    ) -> Result<(), Fault<WaitFailure>> {
        write_field(Master(&mut *self.0), value, wait)
    }
}

/// `phy_chip_i2c_readReg`: one byte, a transaction of its own.
///
/// # Errors
///
/// The window ran out before the host was idle at the start or before the
/// command completed.
pub fn read_byte<P: Placement, W: Wait>(
    master: Master<'_, P>,
    byte: Request,
    wait: W,
) -> Result<u8, Fault<W::Exhausted>> {
    wait.open(|window| read(master.0, byte, window))
}

/// `phy_chip_i2c_writeReg`: one byte, a transaction of its own.
///
/// # Errors
///
/// The window ran out before the host was idle at the start or before the
/// command completed.
pub fn write_byte<P: Placement, W: Wait>(
    master: Master<'_, P>,
    byte: Request,
    value: u8,
    wait: W,
) -> Result<(), Fault<W::Exhausted>> {
    wait.open(|window| write(master.0, byte, value, window))
}

/// `phy_i2c_readReg_Mask`: the byte read, the field's value extracted.
///
/// # Errors
///
/// As [`read_byte`].
pub fn read_field<P: Placement, W: Wait>(
    master: Master<'_, P>,
    field: AnalogField<Request>,
    wait: W,
) -> Result<u8, Fault<W::Exhausted>> {
    wait.open(|window| read(master.0, field.address(), window))
        .map(|byte| field.extract(byte))
}

/// `phy_i2c_writeReg_Mask`: one transaction over two commands, the byte
/// read, its field replaced by `value` and every other lane kept, the byte
/// written, all in one window.
///
/// # Errors
///
/// The window ran out at one of the four waits: no write was published if
/// it ran out before the read completed.
pub fn write_field<P: Placement, W: Wait>(
    master: Master<'_, P>,
    value: FieldValue<Request>,
    wait: W,
) -> Result<(), Fault<W::Exhausted>> {
    let byte = value.address();
    wait.open(|window| {
        let read = read(master.0, byte, window)?;
        write(master.0, byte, value.apply(read), window)
    })
}

/// `phy_i2c_master_cmd_mem_init`: the command memory's entries, stored in
/// slot order. The entries are the table's user's; the memory holds what the
/// master's hardware sequences replay.
///
/// SOURCE: BLOB_LIBPHY_PHY_I2C (`phy_i2c_master_cmd_mem_init`).
pub fn load_command_memory<P: Placement>(
    command_ram: &mut PhyI2cCommandRam<P>,
    entries: &[(Address, u8); command_memory::COUNT],
) {
    for (index, (address, value)) in Index::every().into_iter().zip(entries) {
        command_ram.write_command_memory(index, |w| {
            w.set_block(address.block())
                .set_register(address.index())
                .set_data(*value);
        });
    }
}

/// One read in `window`: the start's busy sample, the host map, the read
/// mask, the command, its completion, the data.
fn read<P: Placement, W: Window>(
    master: &mut I2cAnaMst<P>,
    byte: Request,
    window: &mut W,
) -> Result<u8, Fault<W::Exhausted>> {
    let route = byte.route();
    let fault = |exhausted| Fault {
        address: byte.address(),
        exhausted,
    };
    // The busy sample before the start is ours, not the ROM leaf's:
    // `phy_chip_i2c_readReg_org` (rev0 ROM, 0x2f829ffa) publishes the read
    // mask and the command without one and polls only after the start. A
    // host busy at the start waits in the transaction's window.
    // SOURCE: BX12_S31_I2C_HOST_PUBLICATION_20261027
    // (`chips/esp32s31/registers/evidence/bx-irq-123-131.toml`): read-org
    // complete, the command published at +0x22, the busy poll at
    // +0x24..+0x2a, the data at +0x2e..+0x32. Its wrapper's table calls are
    // those of [`write`].
    window
        .until_idle(|| !is_busy(master, route.host))
        .map_err(fault)?;
    configure_host_map(master);
    publish_read_mask(master, route);
    publish_command(master, route.host, byte.address(), 0, ReadWrite::Read);
    window
        .after_start(|| !is_busy(master, route.host))
        .map_err(fault)?;
    Ok(data(master, route.host))
}

/// One write in `window`: the start's busy sample, the host map, the
/// command, its completion. The read mask is kept, as the vendor leaf keeps
/// it.
///
/// SOURCE: rev0 ROM `phy_chip_i2c_writeReg` (0x2f82a30e) waits for the
/// host's idle before it publishes the command and after.
/// BX12_S31_I2C_HOST_PUBLICATION_20261027
/// (`chips/esp32s31/registers/evidence/bx-irq-123-131.toml`): the command
/// published at +0x4c, the busy poll at +0x4e..+0x54; the leaf's calls
/// through its function table (before the start and its tail call) are
/// what that record leaves unresolved, and none is made here. The tree
/// names two of the wrappers' table calls: the PHY-I2C critical-section
/// callbacks are a single `ret` in the final image and are left out on
/// purpose (`chips/esp32s31/radio/phy/src/channel.rs:5-7`,
/// `chips/esp32s31/radio/phy/src/lifecycle.rs:196-198`). That they are the
/// slots called before the start and at the tail is read from their order,
/// not recorded.
fn write<P: Placement, W: Window>(
    master: &mut I2cAnaMst<P>,
    byte: Request,
    value: u8,
    window: &mut W,
) -> Result<(), Fault<W::Exhausted>> {
    let host = byte.route().host;
    let fault = |exhausted| Fault {
        address: byte.address(),
        exhausted,
    };
    window
        .until_idle(|| !is_busy(master, host))
        .map_err(fault)?;
    configure_host_map(master);
    publish_command(master, host, byte.address(), value, ReadWrite::Write);
    window.after_start(|| !is_busy(master, host)).map_err(fault)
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
        w.set_bbtop_mst0_select(false)
            .set_txrf_mst0_select(false)
            .set_sdm_mst0_select(false)
            .set_rfpll_mst0_select(false)
            .set_bias_mst0_select(false)
            .set_bbpll_mst0_select(true)
            .set_ulp_bod_mst0_select(false)
            .set_bits_11_12_opaque(Bits::constant::<3>())
            .set_saradc_mst0_select(true)
            .set_bits_14_16_opaque(Bits::constant::<7>())
            .set_dig_reg_mst0_select(true);
    });
}

/// Select the parallel host map of the retained-wake stage two.
pub(crate) fn select_parallel_host_map<P: Placement>(master: &mut I2cAnaMst<P>) {
    // SOURCE: BLOB_LIBPHY_PHY_I2C_INIT2_20260907, S31_ESP_PACS_SVD.
    master.modify_ana_conf2(|w| {
        w.set_bbtop_mst0_select(false)
            .set_txrf_mst0_select(true)
            .set_sdm_mst0_select(false)
            .set_rfpll_mst0_select(true)
            .set_bias_mst0_select(false)
            .set_bbpll_mst0_select(false)
            .set_ulp_bod_mst0_select(false)
            .set_bits_11_12_opaque(Bits::constant::<0>())
            .set_saradc_mst0_select(false)
            .set_bits_14_16_opaque(Bits::constant::<0>())
            .set_dig_reg_mst0_select(false);
    });
}

/// Publish the complete complemented read mask used by the vendor leaf.
pub(crate) fn publish_read_mask<P: Placement>(master: &mut I2cAnaMst<P>, block: Route) {
    // SOURCE: ROM_REV0_PHY_I2C, BLOB_LIBPHY_PHY_I2C. The field is the
    // complemented selection with `0xff` above it; the published word's top
    // byte is its fixed `0xff`.
    master.publish_phy_i2c_read_mask(Bits::from_le_bytes(block.read_mask_octets()));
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
                .set_start_or_reset(true);
        }),
        Host::Host1 => master.write_i2c1_ctrl(|w| {
            w.set_slave_addr(address.block())
                .set_slave_reg_addr(address.index())
                .set_data(value)
                .set_read_write(direction)
                .set_start_or_reset(true);
        }),
    }
}

/// Pulse one host's master reset: its start-or-reset bit alone.
pub(crate) fn pulse_master_reset<P: Placement>(master: &mut I2cAnaMst<P>, host: Host) {
    match host {
        Host::Host0 => master.write_i2c0_ctrl(|w| {
            w.set_start_or_reset(true);
        }),
        Host::Host1 => master.write_i2c1_ctrl(|w| {
            w.set_start_or_reset(true);
        }),
    }
}

/// Apply all six timing RMWs of complete rev0 ROM `phy_i2c_clk_sel` in
/// order.
pub(crate) fn configure_clock_selection<P: Placement>(master: &mut I2cAnaMst<P>) {
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_i2c0_ctrl1(|w| {
        w.set_i2c0_sda_side_guard(Bits::constant::<0x2>());
    });
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_i2c0_ctrl1(|w| {
        w.set_i2c0_scl_pulse_dur(Bits::constant::<0x4>());
    });
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_i2c1_ctrl1(|w| {
        w.set_i2c1_sda_side_guard(Bits::constant::<0x2>());
    });
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_i2c1_ctrl1(|w| {
        w.set_i2c1_scl_pulse_dur(Bits::constant::<0x4>());
    });
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_hw_i2c_ctrl(|w| {
        w.set_hw_i2c_sda_side_guard(Bits::constant::<0x2>());
    });
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_hw_i2c_ctrl(|w| {
        w.set_hw_i2c_scl_pulse_dur(Bits::constant::<0x4>());
    });
}

/// Select register mode two, then enable it with a separate fresh RMW
/// (complete rev0 ROM `phy_i2cmst_reg_init`).
pub(crate) fn configure_master_registers<P: Placement>(master: &mut I2cAnaMst<P>) {
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_ana_conf0(|w| {
        w.set_phy_register_mode(Bits::constant::<2>());
    });
    // SOURCE: ROM_REV0_PHY_I2C, S31_ESP_PACS_SVD.
    master.modify_ana_conf0(|w| {
        w.set_phy_register_enable(true);
    });
}

/// Select one of the two complete-ROM BBPLL calibration encodings.
///
/// SOURCE: ROM_REV0_PHY_I2C, BLOB_LIBPHY_PHY_I2C.
pub(crate) fn set_bbpll_calibration<P: Placement>(
    master: &mut I2cAnaMst<P>,
    mode: crate::types::PhyBbpllCalibration,
) {
    master.modify_ana_conf0(|w| {
        w.set_bbpll_cal_mode(mode.into());
    });
}

#[cfg(test)]
mod tests;
