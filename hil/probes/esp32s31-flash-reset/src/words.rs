//! The words the probe keeps, each whole as the hardware has it
//! (`record-words` in the register model's policy, tasks/711 Q-C3), and the
//! reset's pulse.

use oer_chips_esp32s31_hal::system::root::FlashParts;
use oer_chips_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, Reset};
use oer_hil_services_flash_reset::{
    Ctrl2, MMU_CHUNK, ResetLine, ResetState, Resets, TimingCali, Words,
};

/// A reset as the service carries it.
#[inline(always)]
fn line(line: oer_chips_esp32s31_ip_hp_sys_clkrst_block::ResetLine) -> ResetLine {
    ResetLine {
        state: match line.state {
            Reset::Asserted => ResetState::Asserted,
            Reset::Released => ResetState::Released,
        },
        held_out: line.held_out,
    }
}

/// The words as they read now. Inlined, so that the pulse's copy lies in
/// SRAM with it (the image's hot-reach report).
#[inline(always)]
pub fn read(flash: &FlashParts, clocks: &BootClocks) -> Words {
    let spi0 = &flash.cache_side;
    let spi1 = &flash.command_port;
    let resets = clocks.flash_controller_resets();
    let ctrl2 = spi0.read_spi_mem_ctrl2();
    let timing = spi0.read_spi_mem_timing_cali();
    Words {
        cache_side: [
            spi0.read_spi_mem_ctrl().record_word(),
            spi0.read_spi_mem_user().record_word(),
            spi0.read_spi_mem_user1().record_word(),
            spi0.read_spi_mem_user2().record_word(),
            spi0.read_spi_mem_rd_status().record_word(),
            spi0.read_spi_mem_clock().record_word(),
            spi0.read_spi_mem_din_mode().record_word(),
            spi0.read_spi_mem_din_num().record_word(),
        ],
        cache_side_ctrl2: Ctrl2([
            ctrl2.spi_mem_cs_setup_time().get(),
            ctrl2.spi_mem_cs_hold_time().get(),
            ctrl2.spi_mem_ecc_cs_hold_time().get(),
            u32::from(ctrl2.spi_mem_ecc_skip_page_corner()),
            u32::from(ctrl2.spi_mem_ecc_16to18_byte_en()),
            u32::from(ctrl2.spi_mem_split_trans_en()),
            ctrl2.spi_mem_cs_hold_delay().get(),
        ]),
        cache_side_timing: TimingCali([
            u32::from(timing.spi_mem_timing_clk_ena()),
            u32::from(timing.spi_mem_timing_cali()),
            timing.spi_mem_extra_dummy_cyclelen().get(),
            u32::from(timing.spi_mem_dll_timing_cali()),
        ]),
        command_port: [
            spi1.read_ctrl().record_word(),
            spi1.read_clock().record_word(),
            spi1.read_user().record_word(),
            spi1.read_user1().record_word(),
            spi1.read_user2().record_word(),
            spi1.read_timing_cali().record_word(),
        ],
        resets: Resets {
            axi: line(resets.axi),
            apb: line(resets.apb),
        },
    }
}

/// Pulse the flash controller's reset, both resets asserted and then both
/// released, and read the words, with this hart's interrupts masked from
/// before the first write to after the last read. Its code lies in SRAM
/// and reaches nothing outside it (the image's hot-reach report); its
/// stack and the words it returns lie in PSRAM, which the cache keeps
/// reaching (the flash controller's reset is not the PSRAM's). Nothing it
/// runs reads the flash's window. The stretch is 82 instructions (the
/// image's stretch report): 2 writes and 18 reads of registers over the
/// peripheral bus; the cycles it took are its answer, measured from the
/// mask to the last read.
#[oer_portable_hot::hot(1)]
pub fn pulse(flash: &FlashParts, clocks: &mut BootClocks) -> (Words, u32) {
    oer_portable_riscv::interrupt_free(|| {
        let start = oer_portable_riscv::cycle32();
        clocks.reset_flash_controller(Reset::Asserted);
        clocks.reset_flash_controller(Reset::Released);
        let words = read(flash, clocks);
        (words, oer_portable_riscv::cycle32().wrapping_sub(start))
    })
}

/// [`MMU_CHUNK`] entries of the flash MMU from `first`, each read through
/// `MMU_ITEM_INDEX` and `MMU_ITEM_CONTENT`; `None` past the window.
pub fn mmu(flash: &mut FlashParts, first: u16, entries: u16) -> Option<[u32; MMU_CHUNK]> {
    let chunk = u16::try_from(MMU_CHUNK).ok()?;
    let end = first.checked_add(chunk)?;
    if end > entries {
        return None;
    }
    let mut read = [0; MMU_CHUNK];
    for (slot, index) in read.iter_mut().zip(first..end) {
        flash.cache_side.modify_spi_mem_mmu_item_index(|w| {
            w.set_spi_mmu_item_index(u32::from(index));
        });
        *slot = flash.cache_side.read_mmu_item_content().record_word();
    }
    Some(read)
}
