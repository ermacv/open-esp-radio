//! The Wi-Fi MAC register owners and their operations.
//!
//! The owners hold the PAC's generated Wi-Fi MAC parts, taken from the
//! partitions of `oer_soc_espressif_esp32s31_pac::take`; every operation is a sequence of
//! the parts' field accessors, each vendor step with its `SOURCE:`. The
//! owners are generic over where the parts live ([`MacPlacement`]): the chip
//! by default, or host memory in a test, which runs the same operations.

use oer_ip_espressif_wifi_mac_block::{
    ClockedBy, Divisions, Mac, Off, Open, Unreset, clocks,
    receive::{Limits, ReceiveWalker},
    registers::resets,
};
use oer_portable_machine_mmio::{At, Placement, Reaches, ResetBy};
use oer_portable_time_values::CounterRate;
use oer_portable_values_counter::{Hertz, Reading};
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
use crate::radio::domain::WifiPowered;
use crate::radio::phy::registers::RadioPlacement;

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
    /// The placement of the radio's shared words, the line of this MAC's reset among them.
    type Radio: RadioPlacement;
    /// The placement of the parts of `WIFI_MAC`, whose descriptors lie in the
    /// chip's DMA window, whose block the line of [`Self::Radio`] holds in its reset, and whose clocks
    /// run while that domain says so.
    type Mac: Placement
        + Reaches<DmaWindow>
        + for<'l> ResetBy<resets::Mac, MacResetLine<'l, <Self::Radio as RadioPlacement>::ModemSyscon>>
        + for<'c> ClockedBy<clocks::Mac, WifiPowered<'c, Self::Radio>>
        + for<'c> ClockedBy<clocks::Bus, WifiPowered<'c, Self::Radio>>;
    /// The placement of the parts of `MODEM_PWR`.
    type Power: Placement;
    /// The placement of the parts of `WIFI_BB`.
    type Baseband: Placement;
    /// The placement of the parts of `WIFI_BB_BRX`.
    type BasebandRx: Placement;
}

impl MacPlacement for Chip {
    type Radio = crate::radio::phy::registers::ChipPlacement;
    type Mac = At<instances::WifiMac>;
    type Power = At<instances::ModemPwr>;
    type Baseband = At<instances::WifiBb>;
    type BasebandRx = At<instances::WifiBbBrx>;
}

#[cfg(test)]
impl<'a> MacPlacement for HostMemory<'a> {
    type Radio = crate::radio::phy::registers::HostPlacement<'a>;
    type Mac = oer_portable_machine_mmio::Host<'a>;
    type Power = oer_portable_machine_mmio::Host<'a>;
    type Baseband = oer_portable_machine_mmio::Host<'a>;
    type BasebandRx = oer_portable_machine_mmio::Host<'a>;
}

/// Wi-Fi's modem clock module holds both of the MAC's clocks.
impl ClockedBy<clocks::Mac, WifiPowered<'_, <Chip as MacPlacement>::Radio>>
    for At<instances::WifiMac>
{
}
impl ClockedBy<clocks::Bus, WifiPowered<'_, <Chip as MacPlacement>::Radio>>
    for At<instances::WifiMac>
{
}

#[cfg(test)]
impl<'a> ClockedBy<clocks::Mac, WifiPowered<'_, crate::radio::phy::registers::HostPlacement<'a>>>
    for oer_portable_machine_mmio::Host<'a>
{
}
#[cfg(test)]
impl<'a> ClockedBy<clocks::Bus, WifiPowered<'_, crate::radio::phy::registers::HostPlacement<'a>>>
    for oer_portable_machine_mmio::Host<'a>
{
}

/// The words of one instance in host memory, each `fill`.
#[cfg(test)]
fn host_words(size: usize, fill: u32) -> std::vec::Vec<u32> {
    std::vec![fill; size.div_ceil(4)]
}

macro_rules! mac_blocks {
    (
        mac { $($mac:ident = $mac_part:ident: $mac_block:ident,)* }
        power { $($(#[$held:meta])* $power:ident = $power_part:ident: $power_block:ident,)* }
    ) => {
        /// Wi-Fi's words of `MODEM_PWR` but its interrupt bank's. The MAC's three timers lie in
        /// them, outside the reset of the MAC's block: they are stopped as the MAC halts, and as the
        /// words of a MAC that may run them are let go.
        #[must_use = "dropping a radio partition permanently loses its register authority"]
        pub struct WifiPowerWords<P: Placement> {
            $($(#[$held])* pub(crate) $power: $power_block<P>,)*
            /// Whether they may run.
            timers: Timers,
        }

        impl RadioAccess<Chip, Off<At<instances::WifiMac>>> {
            /// Assemble the Wi-Fi register set from the partitions of the PAC root. This performs no
            /// MMIO.
            pub(crate) fn new(
                WifiMacPeripherals {
                    $($mac_part,)*
                    $($power_part,)*
                    wifi_phy_rate_oracle_wifi_bb,
                    wifi_phy_rate_oracle_wifi_bb_brx,
                }: WifiMacPeripherals,
                WifiMacInterfacePeripherals {
                    wifi_mac_interface_address,
                }: WifiMacInterfacePeripherals,
                interrupts: WifiInterruptPeripherals,
                local_time: MacLocalTimePeripherals,
            ) -> Self {
                Self {
                    mac: Off::of(Mac::of(Divisions {
                        $($mac: $mac_part,)*
                        interface_address: wifi_mac_interface_address,
                    })),
                    power: WifiPowerWords { $($power: $power_part,)* timers: Timers::Stopped },
                    baseband: wifi_phy_rate_oracle_wifi_bb,
                    baseband_rx: wifi_phy_rate_oracle_wifi_bb_brx,
                    power_interrupts: power_interrupt_bank(interrupts),
                    local_time: MacLocalTime::new(local_time),
                }
            }
        }

        #[cfg(any(test, feature = "test-support"))]
        impl<'a, A: oer_portable_machine_model::Answers, J: Copy>
            RadioAccess<crate::radio::phy::registers::journal::JournalPlacement<'a, A, J>>
        {
            /// Every part over its instance's memory of `log`.
            fn hooked(
                log: &'a oer_portable_machine_model::JournalLog<A, J>,
                memories: crate::radio::phy::registers::journal::RadioMemories,
            ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
                use oer_portable_machine_mmio::Block;
                Ok(Self {
                    mac: Open::of_modelled(Mac::of(Divisions {
                        $($mac: oer_ip_espressif_wifi_mac_block::registers::$mac_block::new(Block::hooked(log, memories.wifi_mac)?),)*
                        interface_address: oer_ip_espressif_wifi_mac_block::registers::InterfaceAddress::new(Block::hooked(log, memories.wifi_mac)?),
                    })),
                    power: WifiPowerWords {
                        $($power: $power_block::new(Block::hooked(log, memories.modem_pwr)?),)*
                        timers: Timers::Stopped,
                    },
                    baseband: WifiPhyRateOracleWifiBb::new(Block::hooked(log, memories.wifi_bb)?),
                    baseband_rx: WifiPhyRateOracleWifiBbBrx::new(
                        Block::hooked(log, memories.wifi_bb_brx)?,
                    ),
                    power_interrupts: MacPowerInterruptRegisters::new(
                        oer_soc_espressif_esp32s31_pac::modem_pwr::WifiMacPowerInterruptEnable::new(
                            Block::hooked(log, memories.modem_pwr)?,
                        ),
                        oer_soc_espressif_esp32s31_pac::modem_pwr::WifiMacPowerInterruptEvents::new(
                            Block::hooked(log, memories.modem_pwr)?,
                        ),
                    ),
                    local_time: MacLocalTime::hooked(log, memories.modem_pwr)?,
                })
            }
        }

        /// Host memory standing in for every Wi-Fi part: one instance's
        /// words per part, so a test compares every word each operation
        /// leaves.
        #[cfg(test)]
        #[derive(Clone, Debug, Eq, PartialEq)]
        pub(crate) struct HostWords {
            $(pub(crate) $mac_part: std::vec::Vec<u32>,)*
            $(pub(crate) $power_part: std::vec::Vec<u32>,)*
            pub(crate) wifi_phy_rate_oracle_wifi_bb: std::vec::Vec<u32>,
            pub(crate) wifi_phy_rate_oracle_wifi_bb_brx: std::vec::Vec<u32>,
            pub(crate) interface_address: std::vec::Vec<u32>,
            pub(crate) local_time: std::vec::Vec<u32>,
            pub(crate) power_interrupt_enable: std::vec::Vec<u32>,
            pub(crate) power_interrupt_events: std::vec::Vec<u32>,
        }

        #[cfg(test)]
        impl HostWords {
            /// Every part's words, each `fill`.
            pub(crate) fn filled(fill: u32) -> Self {
                let mac = || host_words(instances::wifi_mac::SIZE, fill);
                let power = || host_words(instances::modem_pwr::SIZE, fill);
                Self {
                    $($mac_part: mac(),)*
                    $($power_part: power(),)*
                    wifi_phy_rate_oracle_wifi_bb: host_words(instances::wifi_bb::SIZE, fill),
                    wifi_phy_rate_oracle_wifi_bb_brx: host_words(instances::wifi_bb_brx::SIZE, fill),
                    interface_address: mac(),
                    local_time: power(),
                    power_interrupt_enable: power(),
                    power_interrupt_events: power(),
                }
            }

            /// Every changed word as `(part, byte offset, new value)`, in
            /// part and memory order.
            pub(crate) fn changes(&self, after: &Self) -> std::vec::Vec<(&'static str, usize, u32)> {
                let mut changes = std::vec::Vec::new();
                $(host_changes(stringify!($mac_part), &self.$mac_part, &after.$mac_part, &mut changes);)*
                $(host_changes(stringify!($power_part), &self.$power_part, &after.$power_part, &mut changes);)*
                host_changes("wifi_phy_rate_oracle_wifi_bb", &self.wifi_phy_rate_oracle_wifi_bb, &after.wifi_phy_rate_oracle_wifi_bb, &mut changes);
                host_changes("wifi_phy_rate_oracle_wifi_bb_brx", &self.wifi_phy_rate_oracle_wifi_bb_brx, &after.wifi_phy_rate_oracle_wifi_bb_brx, &mut changes);
                host_changes("interface_address", &self.interface_address, &after.interface_address, &mut changes);
                host_changes("local_time", &self.local_time, &after.local_time, &mut changes);
                host_changes("power_interrupt_enable", &self.power_interrupt_enable, &after.power_interrupt_enable, &mut changes);
                host_changes("power_interrupt_events", &self.power_interrupt_events, &after.power_interrupt_events, &mut changes);
                changes
            }

            /// The owners over this memory.
            pub(crate) fn owners(&mut self) -> HostOwners<'_> {
                HostOwners {
                    registers: RadioAccess {
                        mac: Open::of_modelled(Mac::of(Divisions {
                            $($mac: oer_ip_espressif_wifi_mac_block::registers::$mac_block::host(&mut self.$mac_part)
                                .expect("the part's host words"),)*
                            interface_address: oer_ip_espressif_wifi_mac_block::registers::InterfaceAddress::host(&mut self.interface_address)
                                .expect("the part's host words"),
                        })),
                        power: WifiPowerWords {
                            $($power: $power_block::host(&mut self.$power_part)
                                .expect("the part's host words"),)*
                            timers: Timers::Stopped,
                        },
                        baseband: WifiPhyRateOracleWifiBb::host(&mut self.wifi_phy_rate_oracle_wifi_bb)
                            .expect("the part's host words"),
                        baseband_rx: WifiPhyRateOracleWifiBbBrx::host(&mut self.wifi_phy_rate_oracle_wifi_bb_brx)
                            .expect("the part's host words"),
                        power_interrupts: MacPowerInterruptRegisters::new(
                            oer_soc_espressif_esp32s31_pac::modem_pwr::WifiMacPowerInterruptEnable::host(
                                &mut self.power_interrupt_enable,
                            )
                                .expect("the part's host words"),
                            oer_soc_espressif_esp32s31_pac::modem_pwr::WifiMacPowerInterruptEvents::host(
                                &mut self.power_interrupt_events,
                            )
                                .expect("the part's host words"),
                        ),
                        local_time: MacLocalTime(
                            WifiMacLocalTime::host(&mut self.local_time)
                                .expect("the part's host words"),
                        ),
                    },
                }
            }
        }
    };
}

mac_blocks! {
    mac {
        antenna_init = wifi_mac_antenna_init: AntennaInit,
        beacon_ie_crc = wifi_mac_beacon_ie_crc: BeaconIeCrc,
        beamforming_feedback_test = wifi_mac_beamforming_feedback_test: BeamformingFeedbackTest,
        beamforming_report = wifi_mac_beamforming_report: BeamformingReport,
        block_ack = wifi_mac_block_ack: BlockAck,
        bssid_policy = wifi_mac_bssid_policy: BssidPolicy,
        coex_init = wifi_mac_coex_init: CoexInit,
        cold_handshake = wifi_mac_cold_handshake: ColdHandshake,
        control = wifi_mac_control: Control,
        core_enable = wifi_mac_core_enable: CoreEnable,
        crypto_control = wifi_mac_crypto_control: CryptoControl,
        csi_dump = wifi_mac_csi_dump: CsiDump,
        diagnostic_statistics = wifi_mac_diagnostic_statistics: DiagnosticStatistics,
        he_buffer_status = wifi_mac_he_buffer_status: HeBufferStatus,
        he_color_collision = wifi_mac_he_color_collision: HeColorCollision,
        he_init_prefix = wifi_mac_he_init_prefix: HeInitPrefix,
        interrupt_enable = wifi_mac_interrupt_enable: InterruptEnable,
        interrupt_events = wifi_mac_interrupt_events: InterruptEvents,
        second_interrupt_enable = wifi_mac_second_interrupt_enable: SecondInterruptEnable,
        second_interrupt_events = wifi_mac_second_interrupt_events: SecondInterruptEvents,
        he_init_suffix = wifi_mac_he_init_suffix: HeInitSuffix,
        he_mu_edca_timer = wifi_mac_he_mu_edca_timer: HeMuEdcaTimer,
        he_obss_narrow_band_ru = wifi_mac_he_obss_narrow_band_ru: HeObssNarrowBandRu,
        he_tb_diagnostics = wifi_mac_he_tb_diagnostics: HeTbDiagnostics,
        he_tb_statistics = wifi_mac_he_tb_statistics: HeTbStatistics,
        he_trigger_rx_diagnostics = wifi_mac_he_trigger_rx_diagnostics: HeTriggerRxDiagnostics,
        internal_tx_block_ack = wifi_mac_internal_tx_block_ack: InternalTxBlockAck,
        key_table = wifi_mac_key_table: KeyTable,
        last_rx_buffer = wifi_mac_last_rx_buffer: LastRxBuffer,
        rx_bssid_list = wifi_mac_rx_bssid_list: RxBssidList,
        rx_csi_control = wifi_mac_rx_csi_control: RxCsiControl,
        rx_custom_type = wifi_mac_rx_custom_type: RxCustomType,
        rx_end_state = wifi_mac_rx_end_state: RxEndState,
        rx_filter = wifi_mac_rx_filter: RxFilter,
        rx_hang_statistics = wifi_mac_rx_hang_statistics: RxHangStatistics,
        rx_power_save = wifi_mac_rx_power_save: RxPowerSave,
        rx_runtime_results = wifi_mac_rx_runtime_results: RxRuntimeResults,
        rx_statistics = wifi_mac_rx_statistics: RxStatistics,
        sta_beacon_filter = wifi_mac_sta_beacon_filter: StaBeaconFilter,
        txrx_callbacks = wifi_mac_txrx_callbacks: TxrxCallbacks,
        txrx_prefix = wifi_mac_txrx_prefix: TxrxPrefix,
        txrx_suffix = wifi_mac_txrx_suffix: TxrxSuffix,
        tx_common = wifi_mac_tx_common: TxCommon,
        tx_completion = wifi_mac_tx_completion: TxCompletion,
        // Queues 4 to 7: no operation of the HAL reaches them.
        tx_high_queues = wifi_mac_tx_high_queues: TxHighQueues,
        tx_power_init = wifi_mac_tx_power_init: TxPowerInit,
        tx_queue_control = wifi_mac_tx_queue_control: TxQueueControl,
        tx_queue_vector = wifi_mac_tx_queue_vector: TxQueueVector,
        tx_statistics = wifi_mac_tx_statistics: TxStatistics,
    }
    power {
        aux_tsf_control = wifi_mac_aux_tsf_control: WifiMacAuxTsfControl,
        coex_runtime = wifi_mac_coex_runtime: WifiMacCoexRuntime,
        regdma_control = wifi_mac_regdma_control: WifiMacRegdmaControl,
        rtc_timer_update = wifi_mac_rtc_timer_update: WifiMacRtcTimerUpdate,
        sta_tbtt_target = wifi_mac_sta_tbtt_target: WifiMacStaTbttTarget,
        tsf_load = wifi_mac_tsf_load: WifiMacTsfLoad,
        tsf_status = wifi_mac_tsf_status: WifiMacTsfStatus,
        #[expect(dead_code, reason = "no operation reaches its words; they lie with the MAC's others")]
        tsf_timer = wifi_mac_tsf_timer: WifiMacTsfTimer,
    }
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
    pub(crate) registers: RadioAccess<HostMemory<'a>>,
}

/// The Wi-Fi MAC's free-running counter, which wraps at 32 bits, some 71 minutes: what
/// [`MacLocalTime`] reads and a receive header's time is a reading of.
#[derive(Clone, Copy, Debug)]
pub enum MacTime {}

/// SOURCE: HIL_OPEN_MAC_LOCAL_TIME_RATE_2026_10_03.
pub const MAC_TIME_RATE: CounterRate<MacTime> = CounterRate::new(Hertz::constant::<1_000_000>());

/// The read of the free-running Wi-Fi MAC local-time counter: its owner's, which an open MAC asks for
/// it ([`RadioAccess::mac_local_time`]). Behind a closed clock the word is no time.
pub(crate) struct MacLocalTime<P: Placement = At<instances::ModemPwr>>(WifiMacLocalTime<P>);

impl MacLocalTime {
    /// Take the counter's read from its partition. This performs no MMIO.
    pub(crate) fn new(partition: MacLocalTimePeripherals) -> Self {
        let MacLocalTimePeripherals {
            wifi_mac_local_time,
        } = partition;
        Self(wifi_mac_local_time)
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
    /// The counter now.
    ///
    /// SOURCE: ROM_REV0_PHY_WAIT_I2C_SDM_STABLE, BLOB_LIBPP_MAC_LOCAL_TIME.
    fn now(&self) -> Reading<MacTime> {
        Reading::new(self.0.read_counter().value())
    }
}

/// The Wi-Fi MAC in the state `S` that its block is in
/// ([`oer_ip_espressif_wifi_mac_block::AtReset`] and its neighbours; a run's is open), beside Wi-Fi's
/// words of the other blocks.
///
/// What the MAC does is written once, in its unit: it is reached by [`Self::mac`] and, of an open one,
/// `mac_mut`. The words of `MODEM_PWR` have their owner ([`WifiPowerWords`]). Here stands what writes
/// two of them together.
///
/// ```compile_fail,E0382
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::RadioAccess;
/// fn duplicate(owner: RadioAccess) -> (RadioAccess, RadioAccess) {
///     (owner, owner)
/// }
/// ```
///
/// ```compile_fail,E0499
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::RadioAccess;
/// fn overlap(owner: &mut RadioAccess) {
///     let first = owner.mac_mut();
///     let second = owner.mac_mut();
///     drop((first, second));
/// }
/// ```
#[must_use = "the MAC goes home to Wi-Fi's level"]
pub struct RadioAccess<M: MacPlacement = Chip, S = Open<<M as MacPlacement>::Mac>> {
    /// The MAC: every part of its block but the walker's and the interrupt
    /// banks'.
    pub(crate) mac: S,
    /// Wi-Fi's words of `MODEM_PWR`.
    pub(crate) power: WifiPowerWords<M::Power>,
    /// The low-rate gate's word of the baseband.
    pub(crate) baseband: WifiPhyRateOracleWifiBb<M::Baseband>,
    /// The noise floor's words of the baseband's receiver.
    pub(crate) baseband_rx: WifiPhyRateOracleWifiBbBrx<M::BasebandRx>,
    /// The WDEVPWR interrupt bank: closed as Wi-Fi comes up.
    pub(crate) power_interrupts: MacPowerInterruptRegisters<M>,
    pub(crate) local_time: MacLocalTime<M::Power>,
}

impl<M: MacPlacement, S> RadioAccess<M, S> {
    /// The same registers with the MAC in the state `into` brings it to.
    pub(crate) fn bring<T>(self, into: impl FnOnce(S) -> T) -> RadioAccess<M, T> {
        let (mac, beside) = self.part();
        beside.with(into(mac))
    }

    /// The MAC, and Wi-Fi's words of the other blocks beside it.
    pub(crate) fn part(self) -> (S, RadioAccess<M, ()>) {
        let Self {
            mac,
            power,
            baseband,
            baseband_rx,
            power_interrupts,
            local_time,
        } = self;
        let beside = RadioAccess {
            mac: (),
            power,
            baseband,
            baseband_rx,
            power_interrupts,
            local_time,
        };
        (mac, beside)
    }

    /// The MAC, to read.
    pub fn mac(&self) -> &Mac<M::Mac>
    where
        S: core::ops::Deref<Target = Mac<M::Mac>>,
    {
        &self.mac
    }
}

impl<M: MacPlacement> RadioAccess<M, ()> {
    /// The register set whole again, its MAC `mac`.
    pub(crate) fn with<S>(self, mac: S) -> RadioAccess<M, S> {
        let Self {
            mac: (),
            power,
            baseband,
            baseband_rx,
            power_interrupts,
            local_time,
        } = self;
        RadioAccess {
            mac,
            power,
            baseband,
            baseband_rx,
            power_interrupts,
            local_time,
        }
    }
}

impl<M: MacPlacement, Q> RadioAccess<M, Open<M::Mac, Q>> {
    /// The MAC's local time now, whose readings the receive headers carry.
    pub fn mac_local_time(&self) -> Reading<MacTime> {
        self.local_time.now()
    }
}

impl<M: MacPlacement> RadioAccess<M, Off<M::Mac>> {
    /// Wi-Fi's registers with its clocks on and its power gate open, as `powered` shows. The WDEVPWR
    /// bank is closed here, at each coming up: its enable lies outside the reset of the MAC's block,
    /// and an earlier program or an earlier run may have left a cause open.
    pub(crate) fn clocked(
        self,
        powered: &WifiPowered<'_, M::Radio>,
    ) -> RadioAccess<M, Unreset<M::Mac>> {
        let mut access = self.bring(|mac| mac.clocked(powered));
        let before = access.power_interrupts.seen();
        access.power_interrupts.mask_all_power_interrupts();
        measure::up(before, access.power_interrupts.seen());
        access
    }
}

/// The registers of the receive walker of this chip's MAC.
pub type WifiRxDmaRegisters<M = Chip> = ReceiveWalker<<M as MacPlacement>::Mac>;

/// Take the walker's registers, the MAC to be held to `limits`. This performs no MMIO.
pub(crate) const fn receive_walker(
    partition: WifiRxDmaPeripherals,
    limits: Limits,
) -> WifiRxDmaRegisters {
    let WifiRxDmaPeripherals { wifi_mac_rx_dma } = partition;
    ReceiveWalker::new(wifi_mac_rx_dma, limits)
}

/// The line that holds the MAC's block in its reset, as the owner of its word lends it.
pub(crate) type MacResetLine<'l, P> =
    oer_soc_espressif_esp32s31_pac::modem_syscon::ModemSysconResetsWifiMac<'l, P>;

/// The Wi-Fi power interrupt's bank, as the root hands it out.
const fn power_interrupt_bank(partition: WifiInterruptPeripherals) -> MacPowerInterruptRegisters {
    let WifiInterruptPeripherals {
        wifi_mac_power_interrupt_enable,
        wifi_mac_power_interrupt_events,
    } = partition;
    MacPowerInterruptRegisters::new(
        wifi_mac_power_interrupt_enable,
        wifi_mac_power_interrupt_events,
    )
}

/// The MAC interface selector: the model's `INTERFACE` dictionary, which
/// every interface field of the MAC takes.
pub use oer_ip_espressif_wifi_mac_block::registers::dictionaries::Interface as MacInterface;

/// The words of the MAC's first interrupt bank that its handler has, of this chip.
pub type MacInterruptEventRegisters<M = Chip> =
    oer_ip_espressif_wifi_mac_block::events::MacInterruptEventRegisters<<M as MacPlacement>::Mac>;

pub mod coex;
pub mod interrupt;
pub mod phy_rate;
pub mod regdma;
pub mod slow_clock;
pub mod softap_tsf;
pub mod tsf;

pub use interrupt::{
    MacPowerInterruptCause, MacPowerInterruptObservation, MacPowerInterruptRegisters,
    MacPowerInterruptSnapshot,
};
pub use slow_clock::SlowClockPeriod;
use tsf::Timers;
pub use tsf::{
    AccessPointTsf, AccessPointTsfInstant, StaTbttInterval, StaTbttLead, StaTbttLeads,
    StaTbttSchedule, StationTsf, StationTsfInstant,
};

/// MEASURE: the bank's enable word at each coming up, and behind its opening at rest.
pub mod measure {
    use core::sync::atomic::{AtomicU32, Ordering};
    const N: usize = 8;
    static UPS: AtomicU32 = AtomicU32::new(0);
    static SEEN: [[AtomicU32; 3]; N] = [const { [const { AtomicU32::new(0xdead_beef) }; 3] }; N];
    fn put(up: u32, column: usize, word: u32) {
        if let Some(row) = SEEN.get(up as usize) {
            row[column].store(word, Ordering::SeqCst);
        }
    }
    pub(crate) fn up(before: u32, after: u32) {
        let up = UPS.fetch_add(1, Ordering::SeqCst);
        put(up, 0, before);
        put(up, 1, after);
    }
    pub(crate) fn opened(word: u32) {
        put(UPS.load(Ordering::SeqCst).wrapping_sub(1), 2, word);
    }
    pub fn read() -> (u32, [[u32; 3]; N]) {
        (
            UPS.load(Ordering::SeqCst),
            core::array::from_fn(|i| core::array::from_fn(|j| SEEN[i][j].load(Ordering::SeqCst))),
        )
    }
}
