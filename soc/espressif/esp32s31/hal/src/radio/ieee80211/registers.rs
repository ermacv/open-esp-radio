//! The Wi-Fi MAC register owners and their operations.
//!
//! The owners hold the PAC's generated Wi-Fi MAC parts, taken from the
//! partitions of `oer_soc_espressif_esp32s31_pac::take`; every operation is a sequence of
//! the parts' field accessors, each vendor step with its `SOURCE:`. The
//! owners are generic over where the parts live ([`MacPlacement`]): the chip
//! by default, or host memory in a test, which runs the same operations.

use oer_ip_espressif_wifi_mac_block::registers::{
    AntennaInit, BeaconIeCrc, BeamformingFeedbackTest, BeamformingReport, BlockAck, BssidPolicy,
    CoexInit, ColdHandshake, Control, CoreEnable, CryptoControl, CsiDump, DiagnosticStatistics,
    HeBufferStatus, HeColorCollision, HeInitPrefix, HeInitSuffix, HeMuEdcaTimer,
    HeObssNarrowBandRu, HeTbDiagnostics, HeTbStatistics, HeTriggerRxDiagnostics, InterfaceAddress,
    InternalTxBlockAck, KeyTable, LastRxBuffer, RxBssidList, RxCsiControl, RxCustomType, RxDma,
    RxEndState, RxFilter, RxHangStatistics, RxPowerSave, RxRuntimeResults, RxStatistics,
    SecondInterruptEnable, StaBeaconFilter, TxCommon, TxCompletion, TxHighQueues, TxPowerInit,
    TxQueueControl, TxQueueVector, TxStatistics, TxrxCallbacks, TxrxPrefix, TxrxSuffix,
};
use oer_portable_machine_mmio::{At, Placement, Reaches};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_pac::{
    instances,
    modem_pwr::{
        WifiMacAuxTsfControl, WifiMacCoexRuntime, WifiMacLocalTime, WifiMacRegdmaControl,
        WifiMacRtcTimerUpdate, WifiMacStaTbttTarget, WifiMacTsfLoad, WifiMacTsfStatus,
        WifiMacTsfTimer,
    },
    ownership::{
        MacLocalTimePeripherals, WifiInterruptPeripherals, WifiMacInterfacePeripherals,
        WifiMacPeripherals, WifiRxDmaPeripherals,
    },
    wifi_bb::WifiPhyRateOracleWifiBb,
    wifi_bb_brx::WifiPhyRateOracleWifiBbBrx,
};

use crate::layouts::DmaWindow;
pub use values::*;

mod sealed {
    pub trait Sealed {}
}

#[cfg(any(test, feature = "test-support"))]
pub mod journal;

/// The chip's Wi-Fi MAC parts at their fixed addresses: the owners' default.
pub enum Chip {}

impl sealed::Sealed for Chip {}

/// Every Wi-Fi MAC part in host memory, for tests of the operations.
#[cfg(test)]
pub(crate) struct HostMemory<'a>(core::marker::PhantomData<&'a mut [u32]>);

#[cfg(test)]
impl sealed::Sealed for HostMemory<'_> {}

/// Where the Wi-Fi MAC parts live: [`Chip`], or host memory in a test. One
/// placement per instance the parts lie in. Only this module implements it.
pub trait MacPlacement: sealed::Sealed {
    /// The placement of the parts of `WIFI_MAC`, whose descriptors lie in the
    /// chip's DMA window.
    type Mac: Placement + Reaches<DmaWindow>;
    /// The placement of the parts of `MODEM_PWR`.
    type Power: Placement;
    /// The placement of the parts of `WIFI_BB`.
    type Baseband: Placement;
    /// The placement of the parts of `WIFI_BB_BRX`.
    type BasebandRx: Placement;
}

impl MacPlacement for Chip {
    type Mac = At<instances::WifiMac>;
    type Power = At<instances::ModemPwr>;
    type Baseband = At<instances::WifiBb>;
    type BasebandRx = At<instances::WifiBbBrx>;
}

#[cfg(test)]
impl<'a> MacPlacement for HostMemory<'a> {
    type Mac = oer_portable_machine_mmio::Host<'a>;
    type Power = oer_portable_machine_mmio::Host<'a>;
    type Baseband = oer_portable_machine_mmio::Host<'a>;
    type BasebandRx = oer_portable_machine_mmio::Host<'a>;
}

/// The words of one instance in host memory, each `fill`.
#[cfg(test)]
fn host_words(size: usize, fill: u32) -> std::vec::Vec<u32> {
    std::vec![fill; size.div_ceil(4)]
}

macro_rules! mac_blocks {
    ($($field:ident: $block:ident => $assoc:ident / $instance:ident,)*) => {
        /// The Wi-Fi MAC parts of one register set.
        pub(crate) struct MacBlocks<M: MacPlacement = Chip> {
            $(pub(crate) $field: $block<M::$assoc>,)*
        }

        impl MacBlocks {
            fn from_partition(blocks: WifiMacPeripherals) -> Self {
                let WifiMacPeripherals { $($field,)* } = blocks;
                Self { $($field,)* }
            }

            fn into_partition(self) -> WifiMacPeripherals {
                let Self { $($field,)* } = self;
                WifiMacPeripherals { $($field,)* }
            }
        }

        #[cfg(any(test, feature = "test-support"))]
        impl<'a, A: oer_portable_machine_model::Answers, J: Copy>
            MacBlocks<crate::radio::phy::registers::journal::JournalPlacement<'a, A, J>>
        {
            /// Every part over its instance's memory of `log`.
            fn hooked(
                log: &'a oer_portable_machine_model::JournalLog<A, J>,
                memories: crate::radio::phy::registers::journal::RadioMemories,
            ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
                Ok(Self {
                    $($field: $block::new(oer_portable_machine_mmio::Block::hooked(log, memories.$instance)?),)*
                })
            }
        }

        /// Host memory standing in for every Wi-Fi part: one instance's
        /// words per part, so a test compares every word each operation
        /// leaves.
        #[cfg(test)]
        #[derive(Clone, Debug, Eq, PartialEq)]
        pub(crate) struct HostWords {
            $(pub(crate) $field: std::vec::Vec<u32>,)*
            pub(crate) interface_address: std::vec::Vec<u32>,
            pub(crate) local_time: std::vec::Vec<u32>,
            pub(crate) rx_dma: std::vec::Vec<u32>,
            pub(crate) interrupt_enable: std::vec::Vec<u32>,
            pub(crate) interrupt_events: std::vec::Vec<u32>,
            pub(crate) power_interrupt_enable: std::vec::Vec<u32>,
            pub(crate) power_interrupt_events: std::vec::Vec<u32>,
        }

        #[cfg(test)]
        impl HostWords {
            /// Every part's words, each `fill`.
            pub(crate) fn filled(fill: u32) -> Self {
                Self {
                    $($field: host_words(instances::$instance::SIZE, fill),)*
                    interface_address: host_words(instances::wifi_mac::SIZE, fill),
                    local_time: host_words(instances::modem_pwr::SIZE, fill),
                    rx_dma: host_words(instances::wifi_mac::SIZE, fill),
                    interrupt_enable: host_words(instances::wifi_mac::SIZE, fill),
                    interrupt_events: host_words(instances::wifi_mac::SIZE, fill),
                    power_interrupt_enable: host_words(instances::modem_pwr::SIZE, fill),
                    power_interrupt_events: host_words(instances::modem_pwr::SIZE, fill),
                }
            }

            /// Every changed word as `(part, byte offset, new value)`, in
            /// part and memory order.
            pub(crate) fn changes(&self, after: &Self) -> std::vec::Vec<(&'static str, usize, u32)> {
                let mut changes = std::vec::Vec::new();
                $(host_changes(stringify!($field), &self.$field, &after.$field, &mut changes);)*
                host_changes("interface_address", &self.interface_address, &after.interface_address, &mut changes);
                host_changes("local_time", &self.local_time, &after.local_time, &mut changes);
                host_changes("rx_dma", &self.rx_dma, &after.rx_dma, &mut changes);
                host_changes("interrupt_enable", &self.interrupt_enable, &after.interrupt_enable, &mut changes);
                host_changes("interrupt_events", &self.interrupt_events, &after.interrupt_events, &mut changes);
                host_changes("power_interrupt_enable", &self.power_interrupt_enable, &after.power_interrupt_enable, &mut changes);
                host_changes("power_interrupt_events", &self.power_interrupt_events, &after.power_interrupt_events, &mut changes);
                changes
            }

            /// The owners over this memory.
            pub(crate) fn owners(&mut self) -> HostOwners<'_> {
                let mac = MacBlocks {
                    $($field: $block::host(&mut self.$field).expect("the part's host words"),)*
                };
                HostOwners {
                    registers: WifiRadioRegisters {
                        mac,
                        interface: InterfaceAddress::host(&mut self.interface_address)
                            .expect("the part's host words"),
                        local_time: MacLocalTime(
                            WifiMacLocalTime::host(&mut self.local_time)
                                .expect("the part's host words"),
                        ),
                    },
                    rx_dma: WifiRxDmaRegisters {
                        dma: RxDma::host(&mut self.rx_dma)
                            .expect("the part's host words"),
                    },
                    mac_interrupt_enable: MacInterruptEnableRegisters::new(
                        oer_ip_espressif_wifi_mac_block::registers::InterruptEnable::host(
                            &mut self.interrupt_enable,
                        )
                            .expect("the part's host words"),
                    ),
                    mac_interrupt_events: MacInterruptEventRegisters::new(
                        oer_ip_espressif_wifi_mac_block::registers::InterruptEvents::host(
                            &mut self.interrupt_events,
                        )
                            .expect("the part's host words"),
                    ),
                    power_interrupt: MacPowerInterruptRegisters::new(
                        oer_soc_espressif_esp32s31_pac::modem_pwr::WifiMacPowerInterruptEnable::host(
                            &mut self.power_interrupt_enable,
                        )
                            .expect("the part's host words"),
                        oer_soc_espressif_esp32s31_pac::modem_pwr::WifiMacPowerInterruptEvents::host(
                            &mut self.power_interrupt_events,
                        )
                            .expect("the part's host words"),
                    ),
                }
            }
        }
    };
}

mac_blocks! {
    wifi_phy_rate_oracle_wifi_bb: WifiPhyRateOracleWifiBb => Baseband / wifi_bb,
    wifi_phy_rate_oracle_wifi_bb_brx: WifiPhyRateOracleWifiBbBrx => BasebandRx / wifi_bb_brx,
    wifi_mac_antenna_init: AntennaInit => Mac / wifi_mac,
    wifi_mac_aux_tsf_control: WifiMacAuxTsfControl => Power / modem_pwr,
    wifi_mac_beacon_ie_crc: BeaconIeCrc => Mac / wifi_mac,
    wifi_mac_beamforming_feedback_test: BeamformingFeedbackTest => Mac / wifi_mac,
    wifi_mac_beamforming_report: BeamformingReport => Mac / wifi_mac,
    wifi_mac_block_ack: BlockAck => Mac / wifi_mac,
    wifi_mac_bssid_policy: BssidPolicy => Mac / wifi_mac,
    wifi_mac_coex_init: CoexInit => Mac / wifi_mac,
    wifi_mac_coex_runtime: WifiMacCoexRuntime => Power / modem_pwr,
    wifi_mac_cold_handshake: ColdHandshake => Mac / wifi_mac,
    wifi_mac_control: Control => Mac / wifi_mac,
    wifi_mac_core_enable: CoreEnable => Mac / wifi_mac,
    wifi_mac_crypto_control: CryptoControl => Mac / wifi_mac,
    wifi_mac_csi_dump: CsiDump => Mac / wifi_mac,
    wifi_mac_diagnostic_statistics: DiagnosticStatistics => Mac / wifi_mac,
    wifi_mac_he_buffer_status: HeBufferStatus => Mac / wifi_mac,
    wifi_mac_he_color_collision: HeColorCollision => Mac / wifi_mac,
    wifi_mac_he_init_prefix: HeInitPrefix => Mac / wifi_mac,
    wifi_mac_second_interrupt_enable: SecondInterruptEnable => Mac / wifi_mac,
    wifi_mac_he_init_suffix: HeInitSuffix => Mac / wifi_mac,
    wifi_mac_he_mu_edca_timer: HeMuEdcaTimer => Mac / wifi_mac,
    wifi_mac_he_obss_narrow_band_ru: HeObssNarrowBandRu => Mac / wifi_mac,
    wifi_mac_he_tb_diagnostics: HeTbDiagnostics => Mac / wifi_mac,
    wifi_mac_he_tb_statistics: HeTbStatistics => Mac / wifi_mac,
    wifi_mac_he_trigger_rx_diagnostics: HeTriggerRxDiagnostics => Mac / wifi_mac,
    wifi_mac_internal_tx_block_ack: InternalTxBlockAck => Mac / wifi_mac,
    wifi_mac_key_table: KeyTable => Mac / wifi_mac,
    wifi_mac_last_rx_buffer: LastRxBuffer => Mac / wifi_mac,
    wifi_mac_regdma_control: WifiMacRegdmaControl => Power / modem_pwr,
    wifi_mac_rtc_timer_update: WifiMacRtcTimerUpdate => Power / modem_pwr,
    wifi_mac_rx_bssid_list: RxBssidList => Mac / wifi_mac,
    wifi_mac_rx_csi_control: RxCsiControl => Mac / wifi_mac,
    wifi_mac_rx_custom_type: RxCustomType => Mac / wifi_mac,
    wifi_mac_rx_end_state: RxEndState => Mac / wifi_mac,
    wifi_mac_rx_filter: RxFilter => Mac / wifi_mac,
    wifi_mac_rx_hang_statistics: RxHangStatistics => Mac / wifi_mac,
    wifi_mac_rx_power_save: RxPowerSave => Mac / wifi_mac,
    wifi_mac_rx_runtime_results: RxRuntimeResults => Mac / wifi_mac,
    wifi_mac_rx_statistics: RxStatistics => Mac / wifi_mac,
    wifi_mac_sta_beacon_filter: StaBeaconFilter => Mac / wifi_mac,
    wifi_mac_sta_tbtt_target: WifiMacStaTbttTarget => Power / modem_pwr,
    wifi_mac_tsf_load: WifiMacTsfLoad => Power / modem_pwr,
    wifi_mac_tsf_status: WifiMacTsfStatus => Power / modem_pwr,
    wifi_mac_tsf_timer: WifiMacTsfTimer => Power / modem_pwr,
    wifi_mac_txrx_callbacks: TxrxCallbacks => Mac / wifi_mac,
    wifi_mac_txrx_prefix: TxrxPrefix => Mac / wifi_mac,
    wifi_mac_txrx_suffix: TxrxSuffix => Mac / wifi_mac,
    wifi_mac_tx_common: TxCommon => Mac / wifi_mac,
    wifi_mac_tx_completion: TxCompletion => Mac / wifi_mac,
    // Queues 4 to 7: no operation of the HAL reaches them.
    wifi_mac_tx_high_queues: TxHighQueues => Mac / wifi_mac,
    wifi_mac_tx_power_init: TxPowerInit => Mac / wifi_mac,
    wifi_mac_tx_queue_control: TxQueueControl => Mac / wifi_mac,
    wifi_mac_tx_queue_vector: TxQueueVector => Mac / wifi_mac,
    wifi_mac_tx_statistics: TxStatistics => Mac / wifi_mac,
}

/// Append the changed words of one part's memory.
#[cfg(test)]
fn host_changes(
    part: &'static str,
    before: &[u32],
    after: &[u32],
    changes: &mut std::vec::Vec<(&'static str, usize, u32)>,
) {
    for (word, (before, after)) in before.iter().zip(after).enumerate() {
        if before != after {
            changes.push((part, word * 4, *after));
        }
    }
}

/// The Wi-Fi owners over [`HostWords`].
#[cfg(test)]
pub(crate) struct HostOwners<'a> {
    pub(crate) registers: WifiRadioRegisters<HostMemory<'a>>,
    pub(crate) rx_dma: WifiRxDmaRegisters<HostMemory<'a>>,
    pub(crate) mac_interrupt_enable: MacInterruptEnableRegisters<HostMemory<'a>>,
    pub(crate) mac_interrupt_events: MacInterruptEventRegisters<HostMemory<'a>>,
    pub(crate) power_interrupt: MacPowerInterruptRegisters<HostMemory<'a>>,
}

/// The read of the free-running Wi-Fi MAC local-time counter.
///
/// The generated part is a `Copy` reader: reading the counter has no side
/// effect and no part writes it, so the radio PHY (its SDM-stability
/// deadline) and the Wi-Fi MAC (the time its receive timestamps count in)
/// each hold a copy.
pub struct MacLocalTime<P: Placement = At<instances::ModemPwr>>(WifiMacLocalTime<P>);

impl<P: Placement> Clone for MacLocalTime<P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P: Placement> Copy for MacLocalTime<P> {}

impl MacLocalTime {
    /// Take the counter's read from its partition. This performs no MMIO.
    pub(crate) fn new(partition: MacLocalTimePeripherals) -> Self {
        let MacLocalTimePeripherals {
            wifi_mac_local_time,
        } = partition;
        Self(wifi_mac_local_time)
    }
}

#[cfg(test)]
impl<'a> MacLocalTime<oer_portable_machine_mmio::Host<'a>> {
    pub(crate) fn host(
        words: &'a mut [u32],
    ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        WifiMacLocalTime::host(words).map(Self)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a, H: oer_portable_machine_mmio::hook::Hook>
    MacLocalTime<oer_portable_machine_mmio::hook::Hooked<'a, H>>
{
    /// The counter's read over `memory` of a test's hook.
    pub(crate) fn hooked(
        hook: &'a H,
        memory: H::Memory,
    ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        oer_portable_machine_mmio::Block::hooked(hook, memory)
            .map(|block| Self(WifiMacLocalTime::new(block)))
    }
}

impl<P: Placement> MacLocalTime<P> {
    /// The counter now: a full-width wrapping value in microseconds, at the
    /// system timer's rate (observed on hardware).
    ///
    /// SOURCE: ROM_REV0_PHY_WAIT_I2C_SDM_STABLE, BLOB_LIBPP_MAC_LOCAL_TIME.
    pub fn now(self) -> u32 {
        self.0.read_counter().value()
    }
}

impl<P: Placement> core::fmt::Debug for MacLocalTime<P> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("MacLocalTime")
    }
}

/// The Wi-Fi MAC register set: every Wi-Fi MAC part but the RX descriptor
/// walker's and the two interrupt banks, with a copy of the MAC local-time
/// read.
///
/// Its operations are the vendor's register leaves, each over the parts'
/// field accessors; it has no generic address or value write.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct WifiRadioRegisters<M: MacPlacement = Chip> {
    pub(crate) mac: MacBlocks<M>,
    pub(crate) interface: InterfaceAddress<M::Mac>,
    local_time: MacLocalTime<M::Power>,
}

/// The Wi-Fi MAC partitions of the PAC root with a copy of the MAC
/// local-time read: what a concurrent split hands the Wi-Fi client.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct WifiMacPartition {
    mac: WifiMacPeripherals,
    interface: WifiMacInterfacePeripherals,
    local_time: MacLocalTime,
}

impl WifiMacPartition {
    /// Take the partitions of `oer_soc_espressif_esp32s31_pac::take`. This performs no
    /// MMIO.
    pub(crate) fn new(
        mac: WifiMacPeripherals,
        interface: WifiMacInterfacePeripherals,
        local_time: MacLocalTime,
    ) -> Self {
        Self {
            mac,
            interface,
            local_time,
        }
    }

    /// The MAC local-time read this partition holds a copy of.
    pub const fn mac_local_time(&self) -> MacLocalTime {
        self.local_time
    }
}

impl WifiRadioRegisters {
    /// Assemble the Wi-Fi register set. This performs no MMIO.
    pub fn new(partition: WifiMacPartition) -> Self {
        let WifiMacPartition {
            mac,
            interface:
                WifiMacInterfacePeripherals {
                    wifi_mac_interface_address,
                },
            local_time,
        } = partition;
        Self {
            mac: MacBlocks::from_partition(mac),
            interface: wifi_mac_interface_address,
            local_time,
        }
    }

    /// Return the partition. This performs no MMIO.
    pub fn into_partition(self) -> WifiMacPartition {
        WifiMacPartition {
            mac: self.mac.into_partition(),
            interface: WifiMacInterfacePeripherals {
                wifi_mac_interface_address: self.interface,
            },
            local_time: self.local_time,
        }
    }
}

impl<M: MacPlacement> WifiRadioRegisters<M> {
    /// The MAC local-time read the Wi-Fi registers hold a copy of.
    pub fn mac_local_time(&self) -> MacLocalTime<M::Power> {
        self.local_time
    }

    /// Order descriptor memory and MMIO at a hardware ownership boundary.
    pub fn order_device_accesses(&mut self) {
        oer_portable_machine_riscv::fence();
    }
}

/// The Wi-Fi MAC RX descriptor walker's registers: `RX_CONTROL`,
/// `RX_DESCRIPTOR_BASE`, `RX_NEXT_DESCRIPTOR`, `RX_LAST_DESCRIPTOR`, the high
/// address window and the buffer geometry words. No other register owner
/// reaches them: the HAL's RX DMA engine holds this one, and a MAC
/// initialization that writes the walker's control borrows it.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct WifiRxDmaRegisters<M: MacPlacement = Chip> {
    pub(crate) dma: RxDma<M::Mac>,
}

impl WifiRxDmaRegisters {
    /// Take the walker's registers. This performs no MMIO.
    pub(crate) fn new(partition: WifiRxDmaPeripherals) -> Self {
        let WifiRxDmaPeripherals { wifi_mac_rx_dma } = partition;
        Self {
            dma: wifi_mac_rx_dma,
        }
    }
}

impl<M: MacPlacement> WifiRxDmaRegisters<M> {
    /// Order descriptor memory and MMIO at a hardware ownership boundary.
    pub(crate) fn order_device_accesses(&mut self) {
        oer_portable_machine_riscv::fence();
    }
}

/// The Wi-Fi MAC's interrupt banks, as the root hands them out: the MAC
/// bank's enable word and its events, and the WDEVPWR bank.
pub(crate) fn interrupt_banks(
    partition: WifiInterruptPeripherals,
) -> (
    MacInterruptEnableRegisters,
    MacInterruptEventRegisters,
    MacPowerInterruptRegisters,
) {
    let WifiInterruptPeripherals {
        wifi_mac_interrupt_enable,
        wifi_mac_interrupt_events,
        wifi_mac_power_interrupt_enable,
        wifi_mac_power_interrupt_events,
    } = partition;
    (
        MacInterruptEnableRegisters::new(wifi_mac_interrupt_enable),
        MacInterruptEventRegisters::new(wifi_mac_interrupt_events),
        MacPowerInterruptRegisters::new(
            wifi_mac_power_interrupt_enable,
            wifi_mac_power_interrupt_events,
        ),
    )
}

/// The four ordinary EDCA transmit queues: logical queue `q` lives in the
/// physical bank `3 - q` of the queue-control and queue-vector arrays.
pub(crate) const ORDINARY_QUEUE_COUNT: u8 =
    oer_ip_espressif_wifi_mac_block::registers::control_n::COUNT as u8;

/// Element `position` of an `N`-element register array; `position` is below
/// `N` by its caller's loop or table.
pub(crate) const fn element<const N: usize>(position: usize) -> Index<N> {
    match Index::new(position) {
        Ok(index) => index,
        Err(_) => panic!("a position below the count is an index"),
    }
}

mod values;

pub mod antenna_init;
pub mod block_ack;
pub mod channel;
pub mod coex;
pub mod cold_start;
pub mod crypto;
pub mod enable;
pub mod hal_init_tail;
pub mod he;
pub mod interface_address;
pub mod interrupt;
pub mod last_rx_buffer;
pub mod phy_rate;
pub mod rx;
pub mod sniffer;
pub mod softap_tsf;
pub mod tsf;
pub mod tx;
pub mod txrx_init;

pub use block_ack::{InternalTxBlockAckSnapshot, RxBlockAckEntrySnapshot, TxBlockAckPayload};
pub use coex::init::MacCoexPrioritySnapshot;
pub use crypto::{MacCcmpKeyIdentity, MacCryptoInterface, MacKeyInstallOutcome, MacSppMode};
pub use hal_init_tail::MacRtcCalibration;
pub use he::{
    beamforming::{MacHeBeamformingReportProfile, MacHeBeamformingReportProfileError},
    init_suffix::MAC_MINIMUM_TX_POWER_DBM,
    ofdma::{
        MacHeMpduLength, MacHeTbLinkReservation, MacHeTbProgramError, MacHeTbTidLimit, MacHeTid,
        MacHeTriggerTxQueueSnapshot,
    },
    peer::{MacHeAssociation, MacHePeerConfig},
    tb::{MacHeTbStatistics, MacHeTbTxDiagnostics},
};
pub use interrupt::{
    ConnectedStaWithoutPowerSavePrepared, MacInterruptCause, MacInterruptEnableRegisters,
    MacInterruptEventRegisters, MacInterruptEvents, MacInterruptObservation,
    MacInterruptRawSnapshot, MacInterruptSeen, MacInterruptSeenSet, MacInterruptSideEvent,
    MacInterruptSnapshot, MacPowerInterruptCause, MacPowerInterruptObservation,
    MacPowerInterruptRegisters, MacPowerInterruptSnapshot, MacRxInterrupts, MacRxLane,
};
pub use rx::walker::{Reload, Walker};
pub use rx::{
    dma::MacRxNextDescriptorObservation,
    policy::{MacRoleReceivePolicy, MacStaApReceivePlan, MacStaPolicyMode},
    statistics::{
        MacRxDecodeErrorStatistics, MacRxDecodeErrorStatisticsDelta, MacRxHangStatistics,
        MacRxHangStatisticsDelta, MacRxPrimaryStatistics, MacRxPrimaryStatisticsDelta,
        MacRxStatisticsSnapshot,
    },
};
pub use tsf::StaTbttSchedule;
pub use tx::{
    FecCoding, GuardInterval, HtChannelWidth, MAC_TX_ABORT_SETTLE, MacAckSnr, MacAifsn, MacBackoff,
    MacDsssPreamble, MacHeApepLength, MacHeDcm, MacHeMcs, MacHeRate, MacHeSpatialReuse,
    MacHeTxFormat, MacHeTxParameters, MacHeTxProgram, MacHtAmpduCompletionObservation, MacHtLength,
    MacHtMcs, MacHtRate, MacHtTxFormat, MacHtTxParameters, MacHtTxProgram, MacLegacyLength,
    MacLegacyRate, MacLegacyTxParameters, MacLegacyTxProgram, MacLegacyTxResponse,
    MacMinimumMpduLength, MacOrdinaryTxQueueSnapshot, MacTxAbortOutcome, MacTxCompleted,
    MacTxCompletionObservation, MacTxCompletionStatus, MacTxControlFrame, MacTxDescriptorCount,
    MacTxDetachStuck, MacTxEnd, MacTxEnds, MacTxFlow, MacTxKey, MacTxPowerCode, MacTxProgram,
    MacTxProtection, MacTxPtiProgram, MacTxQueueAborted, MacTxQueueOwnership, MacTxQueuePending,
    MacTxQueueSettings, MacTxTimedOut, MacTxTimeout, RtsErrorDetail, TxCompletionStatus,
    TxErrorDetail,
    power_init::{
        MAC_TX_POWER_ENTRY_COUNT, MacPartialRuPowerSelector, MacTxPowerEntry, MacTxPowerIndex,
        MacTxPowerPair, MacTxPowerTable,
    },
    statistics::MacTxStatisticsSnapshot,
};
pub use txrx_init::MacDelaySlot;
