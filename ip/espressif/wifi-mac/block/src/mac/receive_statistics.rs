//! Typed snapshots of hardware RX counters recovered from the blob decoders.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

use super::Mac;

/// Ordinary receive, completion and interface counters, each of sixteen bits: they go on from
/// `0xffff` to zero, which stand runs of sustained HE20 traffic showed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PrimaryStatistics {
    pub mpdu_count: u16,
    /// The upper half of `WDEVRX_MPDU`, a signed sum and no count of events. Its unit is not known:
    /// the vendor's decoder prints it by forty as `WDEVRX_CFO`.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_debug.o]` `dbg_read_rx_count`.
    pub cfo_accumulator: i16,
    pub fcs_error: u16,
    pub abort: u16,
    pub abort_fcs_pass: u16,
    pub he_sig_b_error: u16,
    pub same_bm_error: u16,
    pub signal_field: u16,
    pub end: u16,
    pub data_success: u16,
    pub other_unicast: u16,
    pub buffer_full: u16,
    pub fifo_overflow: u16,
    pub tkip_error: u16,
    pub bt_block_error: u16,
    pub frequency_hop_error: u16,
    pub last_unmatched_error: u16,
    pub ack_interrupt: u16,
    pub rts_interrupt: u16,
}

/// Baseband and normal-RX decoder error counters, each of ten bits: they go on from `0x3ff` to zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DecodeErrorStatistics {
    pub brx_agc: U32<10>,
    pub brx: U32<10>,
    pub nrx: U32<10>,
    pub nrx_abort: U32<10>,
    pub nrx_agc_exit: U32<10>,
    pub nrx_baseband_off: U32<10>,
    pub nrx_fdm_watchdog: U32<10>,
    pub nrx_restart: U32<10>,
    pub nrx_service: U32<10>,
    pub nrx_tx_over: U32<10>,
    pub nrx_unsupported: U32<10>,
    pub nrx_power_drop: U32<10>,
    pub nrx_he_format: U32<10>,
    pub nrx_ht_sig: U32<10>,
    pub nrx_he_unsupported: U32<10>,
    pub nrx_he_sig_a_crc: U32<10>,
}

/// MAC/baseband hang counters exposed by the same complete decoder.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HangStatistics {
    pub rx: u8,
    pub tx: u8,
    pub rx_tx_hang: u32,
    pub rx_tx_panic: u32,
}

/// One allocation-free view of every field printed by `dbg_read_rx_count`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiveStatistics {
    pub primary: PrimaryStatistics,
    pub decode_errors: DecodeErrorStatistics,
    pub hang: HangStatistics,
}

impl<P: Placement> Mac<P> {
    /// Read only the hang/panic counters for a bounded wait diagnostic.
    /// These are cumulative counters, not a live CCA or receiver-state decode.
    pub fn hang_statistics(&self) -> HangStatistics {
        let hangs = &self.rx_hang_statistics;
        let hang = hangs.read_hang();
        HangStatistics {
            rx: hang.rx_count(),
            tx: hang.tx_count(),
            rx_tx_hang: hangs.read_rx_tx_hang().count(),
            rx_tx_panic: hangs.read_rx_tx_panic().count(),
        }
    }

    /// Read only the receive-buffer starvation counter.
    ///
    /// Unlike [`Self::receive_statistics`], this single-register accessor
    /// is cheap enough to sample at an RX service boundary. It exists so the
    /// live owner can correlate a newly observed starvation event with its
    /// descriptor frontier and software credits without decoding the complete
    /// diagnostic register bank on every wake.
    pub fn receive_buffer_full_count(&self) -> u16 {
        self.rx_statistics.read_buffer_full().count()
    }

    /// Read every statistic decoded by the complete `dbg_read_rx_count`.
    ///
    /// This is a best-effort multi-register diagnostic sample: the hardware
    /// counters continue changing while the snapshot is assembled.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_debug.o]`
    /// `dbg_read_rx_count`, size `0x21a`, and its two format strings.
    pub fn receive_statistics(&self) -> ReceiveStatistics {
        let registers = &self.rx_statistics;
        let mpdu_and_cfo = registers.read_mpdu_and_cfo();
        let abort = registers.read_abort();
        let hangs = &self.rx_hang_statistics;
        let hang = hangs.read_hang();

        ReceiveStatistics {
            primary: PrimaryStatistics {
                mpdu_count: mpdu_and_cfo.mpdu_count(),
                cfo_accumulator: mpdu_and_cfo.cfo_accumulator().cast_signed(),
                fcs_error: registers.read_fcs_error().count(),
                abort: abort.count(),
                abort_fcs_pass: abort.fcs_pass_count(),
                he_sig_b_error: registers.read_nrx_he_sig_b_error().count(),
                same_bm_error: registers.read_same_bm_error().count(),
                signal_field: registers.read_signal_field().count(),
                end: registers.read_end().count(),
                data_success: registers.read_data_success().count(),
                other_unicast: registers.read_other_unicast().count(),
                buffer_full: registers.read_buffer_full().count(),
                fifo_overflow: registers.read_fifo_overflow().count(),
                tkip_error: registers.read_tkip_error().count(),
                bt_block_error: registers.read_bt_block_error().count(),
                frequency_hop_error: registers.read_frequency_hop_error().count(),
                last_unmatched_error: registers.read_last_unmatched_error().count(),
                ack_interrupt: registers.read_ack_interrupt().count(),
                rts_interrupt: registers.read_rts_interrupt().count(),
            },
            decode_errors: DecodeErrorStatistics {
                brx_agc: registers.read_brx_error_agc().count(),
                brx: registers.read_brx_error().count(),
                nrx: registers.read_nrx_error().count(),
                nrx_abort: registers.read_nrx_error_abort().count(),
                nrx_agc_exit: registers.read_nrx_error_agc_exit().count(),
                nrx_baseband_off: registers.read_nrx_error_baseband_off().count(),
                nrx_fdm_watchdog: registers.read_nrx_error_fdm_watchdog().count(),
                nrx_restart: registers.read_nrx_error_restart().count(),
                nrx_service: registers.read_nrx_error_service().count(),
                nrx_tx_over: registers.read_nrx_error_tx_over().count(),
                nrx_unsupported: registers.read_nrx_unsupported().count(),
                nrx_power_drop: registers.read_nrx_error_power_drop().count(),
                nrx_he_format: registers.read_nrx_he_format().count(),
                nrx_ht_sig: registers.read_nrx_ht_sig_error().count(),
                nrx_he_unsupported: registers.read_nrx_he_unsupported().count(),
                nrx_he_sig_a_crc: registers.read_nrx_he_sig_a_crc().count(),
            },
            hang: HangStatistics {
                rx: hang.rx_count(),
                tx: hang.tx_count(),
                rx_tx_hang: hangs.read_rx_tx_hang().count(),
                rx_tx_panic: hangs.read_rx_tx_panic().count(),
            },
        }
    }
}

#[cfg(test)]
mod tests;
