//! Wi-Fi's level over the shared radio: its power and its clocks, as one
//! guard, and the MAC's part, whose type says what its block is.
//!
//! The concurrent split hands Wi-Fi its MAC partition (its interrupt banks
//! are the root's to hand out: the MAC bank's events to its handler, its
//! enable word to the receive port); the modem clocks and every shared
//! register stay with the radio's domain.
//!
//! [`WifiOff::on`] is the one way to have Wi-Fi on: its power-up (its power
//! gate, its low-power clock, its block's reset), then its module's clocks
//! through the modem clock accounting, for the length of a body. The body is
//! given the MAC's part and gives it back at rest ([`MacAtRest`]), or it does
//! not compile. Every way out of it takes the level down: the clocks, then
//! the power. Neither waits, and neither can refuse.
//!
//! | Part | What its block is | What it offers |
//! |---|---|---|
//! | [`UnresetMac`] | clocked, not reset since | its first reset; to be given back |
//! | [`ResetMac`] | at its reset | the release of what an ended run built over it; one cold preparation; to be given back |
//! | [`PreparedMac`] | prepared, its walker off, its core held | the core's opening; to be given back |
//! | [`OpenMac`] | its core open | the ring's publication, the queues, the port's operations; its halt |
//! | [`HaltedMac`] | asked to stop | its reset, by [`WifiOn`] alone |
//!
//! There is one value of the MAC, moved from state to state: no state is told
//! by a token beside it. A reset ends every claim about the block and no right
//! to it, so it takes the MAC in the one state it may be reset from and gives
//! back [`ResetMac`]. What an ended run built over the block is released by a
//! borrow of that value: its type names the instance, and its being alive the
//! run, for the next preparation takes it.
//!
//! A MAC whose core is open comes back only through its halt and its block's
//! reset.
//!
//! The runtime MAC HAL needs no radio domain, because the Wi-Fi hot path
//! touches Wi-Fi registers only.

use core::marker::PhantomData;

use crate::radio::ieee80211::registers::{
    Chip, MacPlacement, WifiRadioRegisters, WifiRxDmaRegisters,
};
use crate::radio::phy::{frequency::PhyChannelWidth, registers::RadioPlacement};
use crate::{
    radio::domain::RadioDomain,
    radio::ieee80211::{
        dma::receive::{WalkerEdge, WalkerEnabled},
        mac::{MacBusy, WifiMacHal},
        station_wake::StationWakeState,
        tx_queue::{MacTransmit, NoTransmit, TxQueues},
    },
    system::owner::RadioAccess,
    system::root::WifiPartition,
};

/// What Wi-Fi's level stands on: the owner of the radio's domain while Wi-Fi
/// is on. The registered PHY's guard is one; a host test's is the domain
/// itself.
pub trait LendsRadio {
    /// The placement of the domain's registers.
    type Placement: RadioPlacement;
    /// Lend the radio's domain.
    fn radio(&mut self) -> &mut RadioDomain<Self::Placement>;
}

impl<P: RadioPlacement> LendsRadio for RadioDomain<P> {
    type Placement = P;
    fn radio(&mut self) -> &mut RadioDomain<P> {
        self
    }
}

/// Wi-Fi off: its MAC's registers, neither powered nor clocked.
///
/// Construction performs no MMIO.
#[must_use = "the Wi-Fi client retains its radio partition"]
pub struct WifiOff<M: MacPlacement = Chip> {
    mac: WifiRadioRegisters<M>,
}

impl WifiOff {
    /// Take the partition of a concurrent split: Wi-Fi, and the receive
    /// walker's registers by value, which the receive ring's parts hold
    /// (`RxRingParts`). This performs no MMIO.
    pub fn from_partition(partition: WifiPartition) -> (Self, WifiRxDmaRegisters) {
        let (mac, rx_dma) = partition.into_parts();
        (
            Self {
                mac: WifiRadioRegisters::new(mac),
            },
            rx_dma,
        )
    }

    /// Return the partition, with the walker's registers. This performs no
    /// MMIO.
    pub fn into_partition(self, rx_dma: WifiRxDmaRegisters) -> WifiPartition {
        WifiPartition::from_parts(self.mac.into_partition(), rx_dma)
    }
}

impl<M: MacPlacement> WifiOff<M> {
    /// Wi-Fi on for the length of `body`, over the radio `over` lends, after
    /// the PHY's registration.
    ///
    /// Up: its power gate opens first, its low-power clock is selected, its
    /// baseband and MAC are reset, and its module's clocks go on through the
    /// modem clock accounting, which switches on only what no other module
    /// holds. Down, at the body's end or at this future's: the clocks, the
    /// low-power clock at its reset values, the power gate last.
    ///
    /// The body is given the MAC, its block not reset since the clocks came
    /// on, and gives it back at rest. This future is pinned where it is made.
    ///
    /// A future let go in its middle takes the level down too, and loses the
    /// MAC's part, which the body had: nothing drops an operation on hardware.
    ///
    /// ```no_run
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{LendsRadio, WifiOff};
    /// async fn powered<R: LendsRadio>(wifi: WifiOff, phy: &mut R) -> WifiOff {
    ///     let (wifi, ()) = wifi.on(phy, async |_on, mac| (mac.into(), ())).await;
    ///     wifi
    /// }
    /// ```
    ///
    /// There is no way out without the MAC:
    ///
    /// ```compile_fail,E0308
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{LendsRadio, WifiOff};
    /// async fn powered<R: LendsRadio>(wifi: WifiOff, phy: &mut R) {
    ///     let _ = wifi.on(phy, async |_on, _mac| ()).await;
    /// }
    /// ```
    ///
    /// What Wi-Fi is on over does not end under it:
    ///
    /// ```compile_fail,E0505
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{LendsRadio, WifiOff};
    /// async fn powered<R: LendsRadio>(wifi: WifiOff, mut phy: R) {
    ///     let on = wifi.on(&mut phy, async |_on, mac| (mac.into(), ()));
    ///     drop(phy);
    ///     let _ = on.await;
    /// }
    /// ```
    pub async fn on<R: LendsRadio, T>(
        self,
        over: &mut R,
        body: impl AsyncFnOnce(&mut WifiOn<'_, R>, UnresetMac<M>) -> (MacAtRest<M>, T),
    ) -> (Self, T) {
        let Self { mac } = self;
        let level = Level::up(over);
        let mac = UnresetMac {
            access: RadioAccess::from_clocked(mac, StationWakeState::default()),
        };
        let (MacAtRest { access }, out) = body(&mut WifiOn { over: level.over }, mac).await;
        (
            Self {
                mac: access.into_registers(),
            },
            out,
        )
    }
}

/// Wi-Fi's power and clocks: up while it lives.
struct Level<'r, R: LendsRadio> {
    over: &'r mut R,
}

impl<'r, R: LendsRadio> Level<'r, R> {
    /// The guard is made before the level's first write.
    fn up(over: &'r mut R) -> Self {
        let level = Self { over };
        let radio = level.over.radio();
        radio.power_up_wifi();
        radio.enable_wifi_clocks();
        level
    }
}

impl<R: LendsRadio> Drop for Level<'_, R> {
    fn drop(&mut self) {
        let radio = self.over.radio();
        radio.release_wifi_clocks();
        radio.power_down_wifi();
    }
}

/// Wi-Fi on, as the body of [`WifiOff::on`] has it.
#[must_use = "Wi-Fi is on for the length of its body"]
pub struct WifiOn<'r, R: LendsRadio> {
    over: &'r mut R,
}

impl<R: LendsRadio> WifiOn<'_, R> {
    /// What Wi-Fi is on over: the registered PHY.
    pub fn over(&mut self) -> &mut R {
        self.over
    }

    /// The first reset of the MAC's block since its clocks came on, and the
    /// write-back of what the block's other owners keep in it, for a channel of
    /// `width`. A few writes and one read, with no wait and no failure.
    ///
    /// The pulse is `modem_clock_module_mac_reset(PERIPH_WIFI_MODULE)`'s,
    /// through `modem_syscon_ll_reset_wifimac`; the write-back is
    /// [`SharedRadioRegisters::write_back_wifi_mac_foreign_words`](crate::radio::modem::SharedRadioRegisters::write_back_wifi_mac_foreign_words).
    pub fn first_reset<M: MacPlacement>(
        &mut self,
        mac: UnresetMac<M>,
        width: PhyChannelWidth,
    ) -> ResetMac<M> {
        let UnresetMac { access } = mac;
        self.over.radio().reset_wifi_mac_block(width);
        ResetMac { access }
    }

    /// The reset that ends every stop, after the walker's edge and the MAC's
    /// stop request and its hold, which `halted` is: the same writes as
    /// [`Self::first_reset`]. The reset, not the MAC's activity, proves that the
    /// hardware no longer writes: the MAC at its reset is what the receive
    /// ring's release and the transmit half's retirement borrow.
    ///
    /// The keys of the run go with it ([`ResetMac::erase_keys`]).
    ///
    /// A running MAC is not reset:
    ///
    /// ```compile_fail,E0308
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{LendsRadio, OpenMac, WifiOn};
    /// use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::PhyChannelWidth;
    /// fn reset<R: LendsRadio>(on: &mut WifiOn<'_, R>, running: OpenMac) {
    ///     let _ = on.reset_halted(running, PhyChannelWidth::Mhz20);
    /// }
    /// ```
    pub fn reset_halted<M: MacPlacement>(
        &mut self,
        halted: HaltedMac<M>,
        width: PhyChannelWidth,
    ) -> ResetMac<M> {
        let HaltedMac { access } = halted;
        use core::sync::atomic::Ordering::Relaxed;
        let put = |at: usize, value: u32| {
            if let Some(cell) = MEASURE_740.get(at) {
                cell.store(value, Relaxed);
            }
        };
        let held = |at: u32| -> u32 {
            (0..250_u32)
                .map(|word| u32::from(measure_word(at + word * 4) != 0))
                .sum()
        };
        const TABLE: u32 = 0x2010_4000 + 0x1800;
        const ENABLE: u32 = 0x2010_4c40;
        const WINDOW: u32 = 0x2010_4c70;
        put(0, held(TABLE));
        // A cause that is not raised, so that no handler runs of it.
        let quiet = !measure_word(0x2010_4c44) & !measure_word(0x2010_4c48) & 0x19a8_79e0;
        let one = quiet & quiet.wrapping_neg();
        measure_write(ENABLE, one);
        measure_write(WINDOW, 0x1230_0000);
        put(1, measure_word(ENABLE));
        put(2, measure_word(WINDOW));
        self.over.radio().reset_wifi_mac_block(width);
        put(3, measure_word(ENABLE));
        put(4, measure_word(WINDOW));
        measure_write(ENABLE, 0);
        measure_write(WINDOW, 0x2f00_0000);
        put(5, held(TABLE));
        let mut mac = ResetMac { access };
        let began = measure_cycles();
        mac.erase_keys();
        put(6, measure_cycles().wrapping_sub(began));
        put(7, held(TABLE));
        // Which words stay, of which value; then the erasure again, and once
        // more after a wait.
        let map = |from: usize| {
            for (word, at) in (0..250_u32).zip(0_usize..) {
                if measure_word(TABLE + word * 4) != 0
                    && let Some(cell) = MEASURE_740.get(from + at / 32)
                {
                    cell.fetch_or(1 << (word % 32), Relaxed);
                }
            }
        };
        for at in 12..60 {
            put(at, 0);
        }
        map(12);
        let mut left = 0_usize;
        for word in 0..250_u32 {
            let value = measure_word(TABLE + word * 4);
            if value != 0 && left < 8 {
                put(20 + left, value);
                left += 1;
            }
        }
        mac.erase_keys();
        map(28);
        let began = measure_cycles();
        while measure_cycles().wrapping_sub(began) < 320_000 {}
        map(36);
        mac.erase_keys();
        map(44);
        put(52, held(TABLE));
        put(8, measure_word(0x2010_7c08));
        put(9, measure_word(0x2010_7c3c));
        put(10, measure_word(0x2010_7c40));
        put(11, one);
        mac
    }
}

/// MEASURE: the last stop's reset.
pub static MEASURE_740: [core::sync::atomic::AtomicU32; 120] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 120];

/// MEASURE: the watchdog's capture now; the first call switches its reset off,
/// so that a timeout leaves its trace.
pub fn measure_capture() {
    use core::sync::atomic::Ordering::Relaxed;
    if MEASURE_740[103].swap(1, Relaxed) == 0 {
        measure_write(0x2010_7c40, 0xa000_0000);
        measure_write(0x2010_7c40, 0);
    }
    MEASURE_740[101].store(measure_word(0x2010_7c40), Relaxed);
    MEASURE_740[102].store(measure_word(0x2010_7c3c), Relaxed);
}

/// MEASURE: the watchdog's word while the radio runs.
pub fn measure_watchdog() {
    use core::sync::atomic::Ordering::Relaxed;
    let put = |at: usize, value: u32| {
        if let Some(cell) = MEASURE_740.get(at) {
            cell.store(value, Relaxed);
        }
    };
    // Its enable word's low bits, sampled each microsecond until they
    // rise, or for the phase's length.
    const STATUS: u32 = 0x2010_7c08;
    const CONTROL: u32 = 0x2010_7c3c;
    const ARMED: u32 = 0x2010_7c40;
    const LOW: u32 = 0x1fff_ffff;
    let (control, armed) = (measure_word(CONTROL), measure_word(ARMED));
    put(100, armed);
    for (phase, (reset, period, micros)) in [
        (0_u32, 1_u32, 100_000_u32),
        (0, 0x10, 200_000),
        (0, 0xaa, 1_500_000),
        (0x8000_0000, 1, 100_000),
    ]
    .into_iter()
    .enumerate()
    {
        // With the reset on the low bits read zero: each phase begins so.
        measure_write(CONTROL, control);
        measure_write(ARMED, 0xa000_0000);
        measure_write(CONTROL, control & !0xffff | period);
        measure_write(ARMED, reset);
        let begin = measure_word(ARMED);
        let (mut at, mut word, mut status) = (u32::MAX, 0, 0);
        let (mut ever, mut rises, mut was) = (0, 0_u32, 0);
        let mut last = measure_cycles();
        let (mut now, mut spent) = (0_u32, 0_u32);
        while now < micros {
            let read = measure_word(ARMED) & LOW;
            if read != 0 && at == u32::MAX {
                at = now;
                word = read;
                status = measure_word(STATUS);
            }
            rises += u32::from(read != 0 && was == 0);
            was = read;
            ever |= read;
            let cycles = measure_cycles();
            spent += cycles.wrapping_sub(last);
            last = cycles;
            now += spent / 320;
            spent %= 320;
        }
        for (offset, value) in [begin, at, word, status, ever, rises, measure_word(ARMED)]
            .into_iter()
            .enumerate()
        {
            put(60 + phase * 10 + offset, value);
        }
    }
    measure_write(CONTROL, control);
    measure_write(ARMED, armed | 0x2000_0000);
    measure_write(ARMED, armed);
}

fn measure_word(at: u32) -> u32 {
    #[expect(unsafe_code, reason = "measure")]
    // SAFETY: measure: a word of a clocked block.
    unsafe {
        (at as usize as *const u32).read_volatile()
    }
}

fn measure_write(at: u32, value: u32) {
    #[expect(unsafe_code, reason = "measure")]
    // SAFETY: measure: as above.
    unsafe {
        (at as usize as *mut u32).write_volatile(value);
    }
}

fn measure_cycles() -> u32 {
    #[cfg(target_arch = "riscv32")]
    {
        oer_portable_machine_riscv::cycle32()
    }
    #[cfg(not(target_arch = "riscv32"))]
    {
        0
    }
}

/// The MAC clocked, its block not reset since.
#[must_use = "Wi-Fi's body gives the MAC back at rest"]
pub struct UnresetMac<M: MacPlacement = Chip> {
    access: RadioAccess<M>,
}

/// The MAC at its reset: the pulse was made with its clocks on, and the
/// foreign words inside the block are written back.
///
/// What the pulse leaves: no queue has a chain, no key entry is valid, no
/// receive agreement stands, the core's gates are closed. What it leaves
/// switched on: the receive walker's enable, with BASE at a value of no
/// storage's (`HW_WIFIMAC_RESET_RING_MEMORY_UNTOUCHED_20261223`); so what makes
/// the block's next use safe clears it first, the ring's release and the
/// preparation.
///
/// It is the proof of the reset, by a borrow, and it serves one preparation:
///
/// ```compile_fail,E0382
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{MacAtRest, ResetMac};
/// fn twice(mac: ResetMac) -> (MacAtRest, MacAtRest) {
///     (mac.into(), mac.into())
/// }
/// ```
///
/// Only [`WifiOn`]'s resets make one:
///
/// ```compile_fail,E0451
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::ResetMac;
/// use oer_soc_espressif_esp32s31_hal::system::owner::RadioAccess;
/// fn made(access: RadioAccess) -> ResetMac {
///     ResetMac { access }
/// }
/// ```
///
/// It lends its registers to read alone, so that nothing of a MAC that was not
/// prepared is started:
///
/// ```compile_fail,E0599
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::ResetMac;
/// fn resumed(mut mac: ResetMac) {
///     mac.access().wifi_mac_hal();
/// }
/// ```
#[must_use = "Wi-Fi's body gives the MAC back at rest"]
pub struct ResetMac<M: MacPlacement = Chip> {
    pub(super) access: RadioAccess<M>,
}

impl<M: MacPlacement> ResetMac<M> {
    /// The MAC's registers, to read.
    pub const fn readings(&self) -> &RadioAccess<M> {
        &self.access
    }

    /// Erase the key table: the ten words of each of its 25 entries written
    /// zero. The block's reset makes every entry invalid and keeps its words,
    /// the key's among them (`HW_WIFIMAC_RESET_KEYS_INVALID_WORDS_KEPT_20261220`),
    /// so without it a run's keys lie in the MAC until others are written over
    /// them. Every stop does it; the first reset does not, for nothing was
    /// installed. The vendor's stop erases no key: ours departs from it by
    /// decision (`mac-stop`, `tools/vendor/run`).
    ///
    /// 250 words read and written in one stretch, with no wait. An entry's
    /// control word keeps its two bits that no field names (29:28).
    pub fn erase_keys(&mut self) {
        self.access.registers.erase_mac_key_table();
    }

    /// The queues, for the transmit half's retirement: its device settles the
    /// chains the reset ended.
    pub fn retiring(&mut self) -> MacTransmit<'_, M> {
        MacTransmit::of(&mut self.access.registers)
    }
}

/// The MAC prepared, its walker off and its core held: nothing of it runs.
///
/// Only a preparation makes one, and an opening takes it, so no core opens by
/// a preparation of an earlier run:
///
/// ```compile_fail,E0382
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{OpenMac, PreparedMac};
/// fn twice(prepared: PreparedMac) -> (OpenMac, OpenMac) {
///     (prepared.open(), prepared.open())
/// }
/// ```
///
/// ```compile_fail,E0451
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::PreparedMac;
/// use oer_soc_espressif_esp32s31_hal::system::owner::RadioAccess;
/// fn made(access: RadioAccess) -> PreparedMac {
///     PreparedMac { access }
/// }
/// ```
#[must_use = "Wi-Fi's body gives the MAC back at rest"]
pub struct PreparedMac<M: MacPlacement = Chip> {
    pub(super) access: RadioAccess<M>,
}

impl<M: MacPlacement> PreparedMac<M> {
    /// Open the core: clocked, its runtime stop held, before the receive
    /// ring's cold publication writes BASE. From here the MAC is at rest again
    /// only through its halt and its block's reset.
    pub fn open(self) -> OpenMac<M> {
        let Self { mut access } = self;
        access.registers.prepare_mac_runtime();
        OpenMac {
            access,
            queues: PhantomData,
        }
    }
}

/// The MAC, its core open: what the ring is published over, and what a port's
/// run works with. It holds the right to the four transmit queues, `Q`, until
/// its halt.
#[must_use = "an open MAC ends by its halt and its block's reset"]
pub struct OpenMac<M: MacPlacement = Chip, Q = TxQueues> {
    access: RadioAccess<M>,
    queues: PhantomData<Q>,
}

impl<M: MacPlacement> OpenMac<M> {
    /// The four transmit queues.
    pub fn transmit(&mut self) -> MacTransmit<'_, M> {
        MacTransmit::of(&mut self.access.registers)
    }

    /// The MAC of a port that sends nothing: the queues given up until its
    /// reset.
    pub fn without_transmit(self) -> OpenMac<M, NoTransmit> {
        let Self { access, queues: _ } = self;
        OpenMac {
            access,
            queues: PhantomData,
        }
    }
}

impl<M: MacPlacement, Q> OpenMac<M, Q> {
    /// The MAC's registers, to read.
    pub const fn readings(&self) -> &RadioAccess<M> {
        &self.access
    }

    /// The MAC's registers, for the run's own operations: its keys, its
    /// agreements, its rules and its readings.
    pub const fn access(&mut self) -> &mut RadioAccess<M> {
        &mut self.access
    }

    /// The MAC's transactions ([`RadioAccess::wifi_mac_hal`]).
    pub fn wifi_mac_hal(&mut self) -> WifiMacHal<'_, M> {
        self.access.wifi_mac_hal()
    }

    /// Release the MAC's receive with the walker started on a published ring:
    /// [`Self::resume`]'s writes.
    pub fn start_receive(&mut self, _walker: &WalkerEnabled) {
        self.resume();
    }

    /// Ask the MAC to stop and wait until it is idle: the request, the
    /// vendor's 20 µs, the activity read until idle, the vendor's 5 µs. The
    /// walker, the ring and the interrupt banks stay as they are, as the
    /// vendor leaves them. The request stays until [`Self::resume`] or a stop.
    ///
    /// The request cuts a chain on the air (`HW_WIFIMAC_STOP_CUTS_TX_20261118`):
    /// that there is none is the caller's proof. It spins for at most 45 µs
    /// (20, 20 and 5) and masks nothing.
    ///
    /// # Errors
    ///
    /// [`MacBusy`]: the MAC did not go idle, which the hardware must not do.
    pub fn quiet<K: oer_portable_time_contracts_settle::SettleCounter + ?Sized>(
        &mut self,
        counter: &K,
    ) -> Result<(), MacBusy> {
        self.wifi_mac_hal().quiet(counter)
    }

    /// Let the MAC run again: the stop request released, then the
    /// no-power-save REGDMA link selected; nothing read.
    pub fn resume(&mut self) {
        self.wifi_mac_hal().resume();
    }
}

/// The MAC with its core not open: what Wi-Fi's body gives back. At its reset
/// the walker's enable stands, and nothing of the block is asked again before
/// its next first reset ([`WifiOn::first_reset`]), which is made with the
/// clocks on. No claim of ours rests on the pulse of Wi-Fi's power-up, whose
/// clocks are off.
///
/// A MAC whose core is open is not at rest, nor is one only asked to stop:
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{MacAtRest, OpenMac};
/// fn rest(running: OpenMac) -> MacAtRest {
///     running.into()
/// }
/// ```
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{HaltedMac, MacAtRest};
/// fn rest(halted: HaltedMac) -> MacAtRest {
///     halted.into()
/// }
/// ```
#[must_use = "Wi-Fi's body gives the MAC back at rest"]
pub struct MacAtRest<M: MacPlacement = Chip> {
    pub(super) access: RadioAccess<M>,
}

impl<M: MacPlacement> MacAtRest<M> {
    /// The MAC's registers, to read.
    pub const fn readings(&self) -> &RadioAccess<M> {
        &self.access
    }
}

impl<M: MacPlacement> From<UnresetMac<M>> for MacAtRest<M> {
    fn from(mac: UnresetMac<M>) -> Self {
        Self { access: mac.access }
    }
}

impl<M: MacPlacement> From<ResetMac<M>> for MacAtRest<M> {
    fn from(mac: ResetMac<M>) -> Self {
        Self { access: mac.access }
    }
}

impl<M: MacPlacement> From<PreparedMac<M>> for MacAtRest<M> {
    fn from(mac: PreparedMac<M>) -> Self {
        Self { access: mac.access }
    }
}

/// The MAC's part on its way to its block's reset: the registers of a MAC
/// whose stop request was made after the walker's edge and held; the right to
/// the queues ended with it. Only [`WifiOn::reset_halted`] takes it and gives
/// the MAC back at its reset, so the ring and the queues' chains, whose release
/// borrows that, are not released while the MAC is not given away.
#[must_use = "Wi-Fi's level resets the halted MAC's block"]
pub struct HaltedMac<M: MacPlacement = Chip> {
    pub(crate) access: RadioAccess<M>,
}

impl<M: MacPlacement> HaltedMac<M> {
    /// Halt the MAC after the walker's `edge`: its stop asked and held on
    /// `counter` for [`MAC_STOP_HOLD`](crate::radio::ieee80211::mac::MAC_STOP_HOLD).
    /// Nothing is read: a MAC that never goes idle is halted as a healthy one.
    pub fn halt<Q, K: oer_portable_time_contracts_settle::SettleCounter + ?Sized>(
        open: OpenMac<M, Q>,
        edge: WalkerEdge,
        counter: &K,
    ) -> Self {
        let OpenMac {
            mut access,
            queues: _,
        } = open;
        access.wifi_mac_hal().request_stop(edge, counter);
        Self { access }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'r, R: LendsRadio> WifiOn<'r, R> {
    /// Wi-Fi taken as on over `over`, for a run over a journal: nothing is
    /// written for it.
    pub const fn for_journal(over: &'r mut R) -> Self {
        Self { over }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<M: MacPlacement> OpenMac<M> {
    /// `access` taken as an open MAC, for a run over a journal: nothing is
    /// written for it.
    pub const fn for_journal(access: RadioAccess<M>) -> Self {
        Self {
            access,
            queues: PhantomData,
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<M: MacPlacement> ResetMac<M> {
    /// `access` taken as a MAC at its reset, for a host model of the stop,
    /// which reset no block.
    pub const fn for_journal(access: RadioAccess<M>) -> Self {
        Self { access }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<M: MacPlacement> WifiOff<M> {
    /// Wi-Fi off over a journal's MAC registers.
    pub(crate) const fn of_registers(mac: WifiRadioRegisters<M>) -> Self {
        Self { mac }
    }
}

#[cfg(test)]
mod tests;
