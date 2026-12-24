//! Both controllers at rest: the one place that writes what a running
//! transfer may not meet, whose words lie in three blocks.

use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::Deadlines;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, FlashClock, Reset};
use oer_soc_espressif_esp32s31_ip_spi_mem_c_block::{Closed, Drained, InputTiming};
use oer_soc_espressif_esp32s31_ip_spi1_mem_c_block::FlashCommandPort;
use oer_soc_espressif_family_boot::{
    WaitFailure,
    wait::{BootDeadline, BootWait},
};

use crate::{FLASH_TUNING, FetchSuspended, Flash, SET_UP};

/// Whose reads a candidate timing is applied to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TimedReads {
    /// The command port's alone.
    CommandPort,
    /// The command port's and the cache's.
    CommandPortAndCache,
}

/// Both controllers while neither runs a transfer: the cache-side one by
/// its own proof, its interface closed; the command port because its
/// owner, lent here, awaits each of its transactions to its end. The
/// reset, a set-up, the flash clock, a controller's clock and the delay
/// path are written here alone. The end of the value opens the interface,
/// its last write.
pub(crate) struct AtRest<'a, P: Placement, Q: Placement, K: Placement> {
    controller: Drained<'a, P>,
    port: &'a mut FlashCommandPort<Q>,
    keeper: &'a mut BootClocks<K>,
}

impl<P: Placement, Q: Placement> Flash<P, Q> {
    /// The controllers at rest: the cache's interface closed, then `idle`
    /// awaited until no transfer runs in the cache-side controller, core
    /// 0's instruction fetch suspended.
    ///
    /// # Errors
    ///
    /// The controller did not come to rest within `idle` or `deadline`:
    /// nothing was written and the interface is open again.
    pub(crate) fn at_rest<'a, K, S, C, D>(
        &'a mut self,
        _suspended: &FetchSuspended<'_, S>,
        keeper: &'a mut BootClocks<K>,
        idle: BootWait,
        deadline: &BootDeadline<'_, C, D>,
    ) -> Result<AtRest<'a, P, Q, K>, WaitFailure>
    where
        K: Placement,
        S: Placement,
        C: Clock<D> + ?Sized,
        D: Deadlines,
    {
        Ok(AtRest {
            controller: deadline.carry(idle, self.controller.close(), Closed::drained)?,
            port: &mut self.port,
            keeper,
        })
    }
}

impl<P: Placement, Q: Placement, K: Placement> AtRest<'_, P, Q, K> {
    /// Both controllers' one set-up: one pulse of the reset they share,
    /// SPI0's words, SPI1's, and the one latch of the timing both share.
    /// The words hold no input timing. The pulse has no settle: the words
    /// read their reset values at the first read after the release.
    ///
    /// The order of the close, the wait, the reset and the words is the
    /// ROM's; the ROM opens the interface before it writes the cache's
    /// read, this set-up after every word.
    ///
    /// SOURCE(esp32s31): pinned rev0 ROM, Blobray function record of
    /// `SPI_init` @0x2f80eb0e (the close at 0x2f80eb22, the poll after it,
    /// the resets released at 0x2f80eb6e and 0x2f80eb74, the open at
    /// 0x2f80ec2c, `spi_cache_mode_switch` called after it); stand run
    /// HW_S31_FLASH_RESET_WORDS_20261221 (both resets asserted, then
    /// released; the words read inside the same masked stretch equal those
    /// read after it).
    pub(crate) fn set_up(&mut self) {
        self.keeper.reset_flash_controller(Reset::Asserted);
        self.keeper.reset_flash_controller(Reset::Released);
        self.controller.set_up(&SET_UP);
        self.port.set_up();
        self.controller.latch_timing();
    }

    /// The flash clock: the keeper's word, which no reset of the
    /// controllers changes.
    pub(crate) fn set_clock(&mut self, clock: FlashClock) {
        self.keeper.set_flash_clock(clock);
    }

    /// The flash clock and both controllers' clocks at the sweep's rate,
    /// then each one's dummy input on its clock.
    ///
    /// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/timing.rs:73-152`
    /// (`set_flash_clock_120mhz`: this order).
    pub(crate) fn select_tuning_clock(&mut self) {
        self.set_clock(FLASH_TUNING);
        self.controller.select_tuning_clock();
        self.port.select_tuning_clock();
        self.controller.select_dummy_input();
        self.port.select_dummy_input();
    }

    /// `timing` applied to `reads` and latched: the shared delays, the
    /// cache's extra dummy only for the cache's reads, the cache-side
    /// controller's latch, the command port's extra dummy and the latch
    /// again (the command port has none of its own).
    ///
    /// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/timing.rs:73-152`
    /// (`set_flash_timing`: this order).
    pub(crate) fn apply(&mut self, timing: InputTiming, reads: TimedReads) {
        self.controller.set_input_delays(timing);
        self.controller.set_timing(match reads {
            TimedReads::CommandPort => None,
            TimedReads::CommandPortAndCache => Some(timing.extra_dummy),
        });
        self.controller.latch_timing();
        self.port.set_timing(timing.extra_dummy);
        self.controller.latch_timing();
    }
}
