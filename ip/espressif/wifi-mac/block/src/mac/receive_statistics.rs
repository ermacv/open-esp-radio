//! Typed snapshots of hardware RX counters recovered from the blob decoders.

use crate::registers::multi_bssid_control::{BssColorEnable, PartialBssColorEnable};
use oer_portable_machine_mmio::Placement;
use oer_portable_time_values::CounterRate;
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_counter::{Hertz, Reading};

use super::Mac;

/// The MAC's count of the time in which the primary channel was busy, which wraps at 32 bits.
#[derive(Clone, Copy, Debug)]
pub enum ChannelBusy {}

/// SOURCE(esp32s31): HW_WIFIMAC_PRIMARY_BUSY_MICROS_20261227: a count a microsecond, within 3 %.
pub const CHANNEL_BUSY_RATE: CounterRate<ChannelBusy> =
    CounterRate::new(Hertz::constant::<1_000_000>());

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

/// Baseband and normal-RX decoder error counters, each of ten bits. `nrx_he_unsupported` stands at `0x3ff` and does not
/// go on from there; how the others end was not seen.
///
/// SOURCE(esp32s31): HW_WIFIMAC_REFUSED_BY_THE_SIGNAL_FIELD_20261231.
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

/// Of [`PrimaryStatistics`] what was received and not given.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiveLosses {
    pub fcs_error: u16,
    pub buffer_full: u16,
    pub fifo_overflow: u16,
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
        let words = &self.words;
        let hang = words.read_hang();
        HangStatistics {
            rx: hang.rx_count(),
            tx: hang.tx_count(),
            rx_tx_hang: words.read_rx_tx_hang().count(),
            rx_tx_panic: words.read_rx_tx_panic().count(),
        }
    }

    /// The three counters of [`PrimaryStatistics`] that say what was received and not given, each word read once.
    pub fn receive_losses(&self) -> ReceiveLosses {
        let words = &self.words;
        ReceiveLosses {
            fcs_error: words.read_fcs_error().count(),
            buffer_full: words.read_buffer_full().count(),
            // MEASURE (tasks/763, H2): the color's word, in place of the count: its enable, its partial bit, its number.
            fifo_overflow: {
                let word = words.read_multi_bssid_control();
                (if word.bss_color_enable() == BssColorEnable::Enabled {
                    0x8000
                } else {
                    0
                }) | (if word.partial_bss_color_enable() == PartialBssColorEnable::Enabled {
                    0x4000
                } else {
                    0
                }) | u16::try_from(word.bss_color().get()).unwrap_or(0xfff)
            },
        }
    }

    /// How long the primary channel was busy, this MAC's own frames among it, counted without end:
    /// two readings give the time between them.
    ///
    /// SOURCE(esp32s31): HW_WIFIMAC_PRIMARY_BUSY_MICROS_20261227,
    /// HW_WIFIMAC_PRIMARY_BUSY_HAS_OWN_FRAMES_20261228,
    /// HW_WIFIMAC_PRIMARY_BUSY_SEES_A_SHORT_FRAME_20261230.
    pub fn channel_busy(&self) -> Reading<ChannelBusy> {
        Reading::new(self.words.read_primary_busy_micros().value())
    }

    /// Read every statistic decoded by the complete `dbg_read_rx_count`.
    ///
    /// This is a best-effort multi-register diagnostic sample: the hardware
    /// counters continue changing while the snapshot is assembled.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_debug.o]`
    /// `dbg_read_rx_count`, size `0x21a`, and its two format strings.
    pub fn receive_statistics(&self) -> ReceiveStatistics {
        let words = &self.words;
        let mpdu_and_cfo = words.read_mpdu_and_cfo();
        let abort = words.read_abort();
        let hang = words.read_hang();

        ReceiveStatistics {
            primary: PrimaryStatistics {
                mpdu_count: mpdu_and_cfo.mpdu_count(),
                cfo_accumulator: mpdu_and_cfo.cfo_accumulator().cast_signed(),
                fcs_error: words.read_fcs_error().count(),
                abort: abort.count(),
                abort_fcs_pass: abort.fcs_pass_count(),
                he_sig_b_error: words.read_nrx_he_sig_b_error().count(),
                same_bm_error: words.read_same_bm_error().count(),
                signal_field: words.read_signal_field().count(),
                end: words.read_end().count(),
                data_success: words.read_data_success().count(),
                other_unicast: words.read_other_unicast().count(),
                buffer_full: words.read_buffer_full().count(),
                fifo_overflow: words.read_fifo_overflow().count(),
                tkip_error: words.read_tkip_error().count(),
                bt_block_error: words.read_bt_block_error().count(),
                frequency_hop_error: words.read_frequency_hop_error().count(),
                last_unmatched_error: words.read_last_unmatched_error().count(),
                ack_interrupt: words.read_ack_interrupt().count(),
                rts_interrupt: words.read_rts_interrupt().count(),
            },
            decode_errors: DecodeErrorStatistics {
                brx_agc: words.read_brx_error_agc().count(),
                brx: words.read_brx_error().count(),
                nrx: words.read_nrx_error().count(),
                nrx_abort: words.read_nrx_error_abort().count(),
                nrx_agc_exit: words.read_nrx_error_agc_exit().count(),
                nrx_baseband_off: words.read_nrx_error_baseband_off().count(),
                nrx_fdm_watchdog: words.read_nrx_error_fdm_watchdog().count(),
                nrx_restart: words.read_nrx_error_restart().count(),
                nrx_service: words.read_nrx_error_service().count(),
                nrx_tx_over: words.read_nrx_error_tx_over().count(),
                nrx_unsupported: words.read_nrx_unsupported().count(),
                nrx_power_drop: words.read_nrx_error_power_drop().count(),
                nrx_he_format: words.read_nrx_he_format().count(),
                nrx_ht_sig: words.read_nrx_ht_sig_error().count(),
                nrx_he_unsupported: words.read_nrx_he_unsupported().count(),
                nrx_he_sig_a_crc: words.read_nrx_he_sig_a_crc().count(),
            },
            hang: HangStatistics {
                rx: hang.rx_count(),
                tx: hang.tx_count(),
                rx_tx_hang: words.read_rx_tx_hang().count(),
                rx_tx_panic: words.read_rx_tx_panic().count(),
            },
        }
    }
}

#[cfg(test)]
mod tests;
