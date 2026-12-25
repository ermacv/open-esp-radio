#![no_std]
#![forbid(unsafe_code)]

//! Espressif's USB Serial/JTAG controller: its console's FIFO, its events and its pads. The
//! unit names no chip: a chip's register model makes the instance a type, and the block's
//! clocks and its reset are the chip's.
//!
//! - [`registers`] is rendered from the unit's facts (`../facts/`).
//! - [`Fifo`] is what the console's task holds: the bytes, the state of the bus and the events'
//!   enables.
//! - [`Wiring`] is the pads, by which the host sees the device or none.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::Placement;
use oer_portable_time_values::Duration;

use registers::{Endpoint, Pads};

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

    /// Whether the bus stands: the host holds it in no reset.
    pub fn bus_stands(&self) -> bool {
        // The bit is set once the reset is released.
        self.0.read_bus_reset_st().usb_bus_reset_st()
    }

    /// Whether the OUT FIFO holds a byte.
    pub fn has_data(&self) -> bool {
        self.0.read_ep1_conf().serial_out_ep_data_avail()
    }

    /// Take one byte from the OUT FIFO, which holds one.
    pub fn pop(&mut self) -> u8 {
        self.0.pop_ep1()
    }

    /// Enable the three events of the console (the host read the last packet, a packet came,
    /// the host reset the bus) and no other: every lane of the word gets its value, whatever
    /// stood there.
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
