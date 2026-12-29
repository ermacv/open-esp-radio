//! The measurement of the transmitter's DC offset: its run, its ready bit and its two comparators.

use oer_portable_machine_mmio::Placement;

use crate::registers::Baseband;

/// What a measurement's comparator reads of its component's offset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OffsetReads {
    High,
    Low,
}

/// The two comparators behind a measurement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxDcComparators {
    pub i: OffsetReads,
    pub q: OffsetReads,
}

impl<P: Placement> Baseband<P> {
    /// Trigger one TX-DC comparator measurement using three fresh RMW edges.
    pub fn trigger_tx_dc_measurement(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_TXDC_CAL, S31_ESP_PACS_SVD.
        self.modify_tx_dc_measurement_control_status(|w| {
            w.set_measurement_enable();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_TXDC_CAL, S31_ESP_PACS_SVD.
        self.modify_tx_dc_measurement_control_status(|w| {
            w.clear_measurement_start();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_TXDC_CAL, S31_ESP_PACS_SVD.
        self.modify_tx_dc_measurement_control_status(|w| {
            w.set_measurement_start();
        });
    }

    /// Sample the TX-DC ready bit exactly once.
    pub fn tx_dc_measurement_is_ready(&self) -> bool {
        self.read_tx_dc_measurement_control_status()
            .measurement_ready()
    }

    /// Preserve the complete ROM's independent I and Q comparator reads.
    pub fn sample_tx_dc_comparators(&self) -> TxDcComparators {
        let i = if self
            .read_tx_dc_measurement_control_status()
            .i_comparator_high()
        {
            OffsetReads::High
        } else {
            OffsetReads::Low
        };
        let q = if self
            .read_tx_dc_measurement_control_status()
            .q_comparator_high()
        {
            OffsetReads::High
        } else {
            OffsetReads::Low
        };
        TxDcComparators { i, q }
    }

    /// Clear TX-DC enable and start through two fresh RMW edges.
    pub fn clear_tx_dc_measurement(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_TXDC_CAL, S31_ESP_PACS_SVD.
        self.modify_tx_dc_measurement_control_status(|w| {
            w.clear_measurement_enable();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_TXDC_CAL, S31_ESP_PACS_SVD.
        self.modify_tx_dc_measurement_control_status(|w| {
            w.clear_measurement_start();
        });
    }
}
