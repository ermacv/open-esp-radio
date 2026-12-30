#![no_std]
#![forbid(unsafe_code)]

//! Espressif's USB Serial/JTAG controller: its console's FIFO, its events and its pads. The
//! unit names no chip: a chip's register model makes the instance a type, and the block's
//! clocks and its reset are the chip's.
//!
//! - [`registers`] is rendered from the unit's facts (`../facts/`).
//! - [`Fifo`] is what the console's task holds: the bytes, the state of the bus and the events'
//!   enables.
//! - [`Handler`] is what the interrupt's handler holds: it takes the [`Event`]s that came.
//! - [`Wiring`] is the pads, by which the host sees the device or none.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, InterruptSource, SourceNumber};
/// Where a block lies: who is generic over it names it, and needs no access of its own.
pub use oer_portable_machine_mmio::{On, Placement, StandsOn};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Set;

use oer_portable_machine_mmio::Shut;
use registers::{Endpoint, Events, Outputs, Pads, clocks};

/// The task's words behind the gate of the block's bus clock.
pub type ShutEndpoint<P> = Shut<Endpoint<P>, clocks::Bus>;
/// The pads' word behind that gate.
pub type ShutPads<P> = Shut<Pads<P>, clocks::Bus>;

/// The registers and the divisions, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}
#[cfg(test)]
mod tests;

/// The bytes of one full-speed bulk packet: the size of the IN FIFO.
///
/// SOURCE(esp32s31): ESP_IDF_4D59230D_SOC_ESP32S31_REGISTER_SOC_USB_SERIAL_JTAG_REG_H, `EP1`: "user
/// can write data (up to 64 bytes) into UART Tx FIFO".
pub const PACKET: usize = 64;

oer_portable_values_bounded::members! {
    /// The events the console uses, of the block's sixteen.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Event {
        /// The IN FIFO became empty: the host read the last packet.
        InEmpty,
        /// The OUT endpoint received a packet.
        OutReceived,
        /// The host reset the bus, as it finds the device anew: a packet that it had not read
        /// is gone, and no other event tells it.
        BusReset,
    }
}

/// The bus as the block sees it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bus {
    /// The host holds it in its reset: what the IN FIFO is given meanwhile is taken too.
    InReset,
    Stands,
}

/// How long the pads are off before the block's reset, for the host to see the device leave:
/// it finds a new one behind it. A leave that the host misses gives a deaf console, whose
/// address the host still uses, and only a cut of the port's power brings that one back.
///
/// Ten frames of the bus. Of ten leaves each the host missed two of 10 us and one of 20 us, and
/// what makes it miss one is not known, so this is far above the last miss.
///
/// SOURCE: HW_S31_USB_LEAVE_LENGTH_20261225, HW_S31_USB_BLOCK_RESET_20261225.
pub const LEAVE: Duration = Duration::from_millis(10);

/// The task's words of the block.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Fifo<P: Placement>(Endpoint<P>);

impl<P: Placement> Fifo<P> {
    pub const fn new(words: Endpoint<P>) -> Self {
        Self(words)
    }

    /// Whether the IN FIFO has room for a byte. After [`send`](Self::send) it has none until
    /// the host read the packet, nor after a bus reset that took the packet, until the host
    /// read another.
    ///
    /// SOURCE: HW_S31_USB_BUS_RESET_TAKES_THE_PACKET_20261224.
    pub fn has_room(&self) -> bool {
        self.0.read_ep1_conf().serial_in_ep_data_free()
    }

    /// Append `byte` to the IN FIFO, which has room.
    pub fn push(&mut self, byte: u8) {
        self.0.push_ep1(byte);
    }

    /// Hand the IN FIFO's bytes to the host as one packet; with none, an empty one.
    pub fn send(&mut self) {
        self.0.trigger_ep1_conf_wr_done();
    }

    /// What the host does with the bus now.
    pub fn bus(&self) -> Bus {
        // The bit is set once the reset is released.
        if self.0.read_bus_reset_st().usb_bus_reset_st() {
            Bus::Stands
        } else {
            Bus::InReset
        }
    }

    /// Whether the OUT FIFO holds a byte.
    pub fn has_data(&self) -> bool {
        self.0.read_ep1_conf().serial_out_ep_data_avail()
    }

    /// Take one byte from the OUT FIFO, which holds one.
    pub fn pop(&mut self) -> u8 {
        self.0.pop_ep1()
    }

    /// Enable the three [`Event`]s and no other: every lane of the word gets its value,
    /// whatever stood there.
    ///
    /// SOURCE: HW_S31_USB_BLOCK_RESET_20261225: the word is 0 behind a power-on and what the
    /// program before wrote behind the software's reset.
    pub fn enable_events(&mut self) {
        self.0.modify_int_ena(|w| {
            w.set_serial_in_empty_int_ena()
                .set_serial_out_recv_pkt_int_ena()
                .set_usb_bus_reset_int_ena()
                .clear_jtag_in_flush_int_ena()
                .clear_sof_int_ena()
                .clear_pid_err_int_ena()
                .clear_crc5_err_int_ena()
                .clear_crc16_err_int_ena()
                .clear_stuff_err_int_ena()
                .clear_in_token_rec_in_ep1_int_ena()
                .clear_out_ep1_zero_payload_int_ena()
                .clear_out_ep2_zero_payload_int_ena()
                .clear_rts_chg_int_ena()
                .clear_dtr_chg_int_ena()
                .clear_get_line_code_int_ena()
                .clear_set_line_code_int_ena();
        });
    }

    /// Mask every event: the word as a reset leaves it.
    pub fn mask_events(&mut self) {
        self.0.modify_int_ena(|w| {
            w.clear_serial_in_empty_int_ena()
                .clear_serial_out_recv_pkt_int_ena()
                .clear_usb_bus_reset_int_ena()
                .clear_jtag_in_flush_int_ena()
                .clear_sof_int_ena()
                .clear_pid_err_int_ena()
                .clear_crc5_err_int_ena()
                .clear_crc16_err_int_ena()
                .clear_stuff_err_int_ena()
                .clear_in_token_rec_in_ep1_int_ena()
                .clear_out_ep1_zero_payload_int_ena()
                .clear_out_ep2_zero_payload_int_ena()
                .clear_rts_chg_int_ena()
                .clear_dtr_chg_int_ena()
                .clear_get_line_code_int_ena()
                .clear_set_line_code_int_ena();
        });
    }
}

/// The handler's words of the block.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Handler<P: Placement>(Events<P>);

impl<P: Placement> Handler<P> {
    pub const fn new(words: Events<P>) -> Self {
        Self(words)
    }

    /// Take the events that came and are enabled, and clear exactly those.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `usb_serial_jtag_ll.h`
    /// (`usb_serial_jtag_ll_get_intsts_mask`, `usb_serial_jtag_ll_clr_intsts_mask`).
    pub fn take_events(&mut self) -> Set<Event> {
        let status = self.0.sample_console_events();
        let events = Set::of_present([
            (status.serial_in_empty_int_st(), Event::InEmpty),
            (status.serial_out_recv_pkt_int_st(), Event::OutReceived),
            (status.usb_bus_reset_int_st(), Event::BusReset),
        ]);
        if !status.is_clear() {
            self.0.acknowledge_console_events(status);
        }
        events
    }
}

impl<I: Outputs> InterruptSource for Handler<At<I>> {
    const SOURCE: SourceNumber = I::EVENT;
}

/// How the pads stand against what the block's reset gives them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Standing {
    /// As a reset leaves them: the device is on the bus.
    AsReset,
    Other,
}

/// The pads and their pull resistors.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Wiring<P: Placement>(Pads<P>);

impl<P: Placement> Wiring<P> {
    pub const fn new(words: Pads<P>) -> Self {
        Self(words)
    }

    /// Every field of the pads' word against its reset value.
    pub fn standing(&self) -> Standing {
        let w = self.0.read_conf0();
        // On: the pull-up of D+ and the pads.
        let on = w.dp_pullup() && w.usb_pad_enable();
        let off = !(w.exchg_pins_override()
            || w.exchg_pins()
            || w.vref_override()
            || w.pad_pull_override()
            || w.dp_pulldown()
            || w.dm_pullup()
            || w.dm_pulldown()
            || w.pullup_value()
            || w.usb_jtag_bridge_en()
            || w.usb_phy_tx_edge_sel());
        if on && off && w.vrefh().get() == 0 && w.vrefl().get() == 0 {
            Standing::AsReset
        } else {
            Standing::Other
        }
    }

    /// Take the device off the bus: both pull-ups and the pads off, by the software's word.
    /// The host sees it behind [`LEAVE`].
    ///
    /// SOURCE: HW_S31_USB_BLOCK_RESET_20261225.
    pub fn leave(&mut self) {
        self.0.modify_conf0(|w| {
            w.set_pad_pull_override()
                .clear_dp_pullup()
                .clear_dm_pullup()
                .clear_usb_pad_enable();
        });
    }
}
