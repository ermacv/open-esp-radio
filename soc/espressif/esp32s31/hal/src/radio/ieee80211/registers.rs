//! The Wi-Fi MAC register owners and their operations.
//!
//! The owners hold the PAC's generated Wi-Fi MAC parts, taken from the
//! partitions of `oer_soc_espressif_esp32s31_pac::take`; every operation is a sequence of
//! the parts' field accessors, each vendor step with its `SOURCE:`. The
//! owners are generic over where the parts live ([`MacPlacement`]): the chip
//! by default, or a journal's memories in a test, which runs the same operations.

use oer_ip_espressif_modem_pwr_block::{
    MacLocalTime, MacPowerInterruptRegisters, MacTime, WifiPowerWords,
};
use oer_ip_espressif_wifi_bb_block::{
    clocked as wifi_bb,
    registers::{LowRateReceiver, NoiseFloor},
};
use oer_ip_espressif_wifi_mac_block::{
    BusClocked, ClockedBy, Mac, Off, Open, Unreset, clocks,
    receive::{Limits, ReceiveWalker},
    registers::resets,
};
use oer_portable_machine_mmio::{At, Placement, Reaches, ResetBy};
use oer_portable_values_counter::Reading;
use oer_soc_espressif_esp32s31_pac::{
    instances,
    ownership::{
        MacLocalTimePeripherals, WifiInterruptPeripherals, WifiMacPeripherals, WifiRxDmaPeripherals,
    },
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

/// Where the Wi-Fi MAC parts live: [`Chip`], or the memories of a journal in a test. One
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
    /// The placement of the parts of `WIFI_BB`, whose receive block's clock is the one of the MAC's
    /// register bus.
    type Baseband: Placement
        + for<'m> wifi_bb::ClockedBy<wifi_bb::clocks::Bus, WifiBus<'m, Self::Mac>>;
}

impl MacPlacement for Chip {
    type Radio = crate::radio::phy::registers::ChipPlacement;
    type Mac = At<instances::WifiMac>;
    type Power = At<instances::ModemPwr>;
    type Baseband = At<instances::WifiBb>;
}

/// The register bus of Wi-Fi has its clock, as a clocked MAC shows: `CLK_WIFI_APB_EN` is the clock of
/// the MAC's registers and of the baseband's receive block
/// (HW_S31_WIFI_BB_BRX_NEEDS_WIFI_APB_20261226).
pub struct WifiBus<'m, P: Placement> {
    _mac: BusClocked<'m, P>,
}

impl<'m, P: Placement> WifiBus<'m, P> {
    /// What `mac` shows of the MAC's bus, said of Wi-Fi's.
    pub(crate) const fn of(mac: BusClocked<'m, P>) -> Self {
        Self { _mac: mac }
    }
}

impl wifi_bb::ClockedBy<wifi_bb::clocks::Bus, WifiBus<'_, <Chip as MacPlacement>::Mac>>
    for At<instances::WifiBb>
{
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

impl RadioAccess<Chip, Off<At<instances::WifiMac>>> {
    /// Assemble the Wi-Fi register set from the partitions of the PAC root. This performs no
    /// MMIO.
    pub(crate) fn new(
        WifiMacPeripherals {
            wifi_mac_words,
            wifi_mac_interrupt_events,
            wifi_mac_second_interrupt_events,
            wifi_power_words,
            wifi_phy_rate_oracle_wifi_bb,
            wifi_phy_rate_oracle_wifi_bb_brx,
        }: WifiMacPeripherals,
        interrupts: WifiInterruptPeripherals,
        local_time: MacLocalTimePeripherals,
    ) -> Self {
        Self {
            mac: Off::of(Mac::of(
                wifi_mac_words,
                wifi_mac_interrupt_events,
                wifi_mac_second_interrupt_events,
            )),
            power: WifiPowerWords::new(wifi_power_words),
            baseband: wifi_phy_rate_oracle_wifi_bb,
            baseband_rx: wifi_phy_rate_oracle_wifi_bb_brx,
            power_interrupts: power_interrupt_bank(interrupts),
            local_time: MacLocalTime::new(local_time.mac_local_time),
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
        use oer_ip_espressif_modem_pwr_block::registers::{
            InterruptEnable, InterruptEvents, LocalTime, WifiWords,
        };
        use oer_portable_machine_mmio::Block;
        Ok(Self {
            mac: Open::of_modelled(Mac::hooked(log, memories.wifi_mac)?),
            power: WifiPowerWords::new(WifiWords::new(Block::hooked(log, memories.modem_pwr)?)),
            baseband: NoiseFloor::new(Block::hooked(log, memories.wifi_bb)?),
            baseband_rx: LowRateReceiver::new(Block::hooked(log, memories.wifi_bb)?),
            power_interrupts: MacPowerInterruptRegisters::new(
                InterruptEnable::new(Block::hooked(log, memories.modem_pwr)?),
                InterruptEvents::new(Block::hooked(log, memories.modem_pwr)?),
            ),
            local_time: MacLocalTime::new(LocalTime::new(Block::hooked(log, memories.modem_pwr)?)),
        })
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
    /// The baseband's noise floor.
    pub(crate) baseband: NoiseFloor<M::Baseband>,
    /// The baseband's receiver of the low rates.
    pub(crate) baseband_rx: LowRateReceiver<M::Baseband>,
    /// The WDEVPWR interrupt bank: closed as Wi-Fi comes up.
    pub(crate) power_interrupts: MacPowerInterruptRegisters<M::Power>,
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
    /// and that of Wi-Fi's power, so a cause that a run before left open would still stand.
    ///
    /// SOURCE: HW_S31_WDEVPWR_ENABLE_OUTLIVES_WIFI_POWER_20261227.
    pub(crate) fn clocked(
        self,
        powered: &WifiPowered<'_, M::Radio>,
    ) -> RadioAccess<M, Unreset<M::Mac>> {
        let mut access = self.bring(|mac| mac.clocked(powered));
        access.power_interrupts.mask_all_power_interrupts();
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
const fn power_interrupt_bank(
    partition: WifiInterruptPeripherals,
) -> MacPowerInterruptRegisters<At<instances::ModemPwr>> {
    let WifiInterruptPeripherals {
        wifi_power_interrupt_enable,
        wifi_power_interrupt_events,
    } = partition;
    MacPowerInterruptRegisters::new(wifi_power_interrupt_enable, wifi_power_interrupt_events)
}

/// The words of the MAC's first interrupt bank that its handler has, of this chip.
pub type MacInterruptEventRegisters<M = Chip> =
    oer_ip_espressif_wifi_mac_block::events::MacInterruptEventRegisters<<M as MacPlacement>::Mac>;

impl<M: MacPlacement, S> RadioAccess<M, S> {
    /// The baseband's measurement of the noise, lent to be read.
    pub const fn noise_floor(&self) -> &NoiseFloor<M::Baseband> {
        &self.baseband
    }
}
