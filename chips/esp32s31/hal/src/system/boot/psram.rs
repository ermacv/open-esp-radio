//! The PSRAM owner: the cache's controller (`PSRAM_MSPI0`), the command port
//! (`PSRAM_MSPI1`), the PSRAM pads and the PSRAM MMU.

use oer_chips_family_boot::{
    Access, Busy,
    mmu::{MmuEntry, MmuRegisters, MmuTarget},
    psram::{PsramCommand, PsramCommandRegisters, PsramControllerRegisters},
};
use oer_portable_bounded::Index;
use oer_portable_bounded::bits::U32;
use oer_portable_mmio::{Fixed, Placement};

use oer_chips_esp32s31_pac::{
    instances, iomux_mspi_pin::IomuxMspiPsramPins, spi_mem_s::Memspi2Psram,
    spi1_mem_s::Memspi3Psram,
};

/// The PSRAM controllers, their pads and the PSRAM MMU.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct PsramRegisters<
    P: Placement = Fixed<{ instances::memspi2::BASE }>,
    Q: Placement = Fixed<{ instances::memspi3::BASE }>,
    R: Placement = Fixed<{ instances::iomux_mspi_pin::BASE }>,
> {
    memspi2: Memspi2Psram<P>,
    memspi3: Memspi3Psram<Q>,
    pins: IomuxMspiPsramPins<R>,
}

impl PsramRegisters {
    /// Own the bootstrap's PSRAM parts.
    pub(crate) fn new(
        memspi2: Memspi2Psram,
        memspi3: Memspi3Psram,
        pins: IomuxMspiPsramPins,
    ) -> Self {
        Self {
            memspi2,
            memspi3,
            pins,
        }
    }

    /// Consume this exact mapped controller/MMU owner to lend its bytes once.
    /// Copyable range observations and unrelated owners grant no loan.
    #[cfg(target_arch = "riscv32")]
    pub fn into_region(
        mapped: oer_chips_family_boot::psram::MappedPsram<Self>,
    ) -> &'static mut [u8] {
        let (registers, mapped) = mapped.into_parts();
        // Retire every remap authority before issuing the static loan.
        drop(registers);
        #[expect(
            unsafe_code,
            reason = "the consumed HAL partition owns this PSRAM mapping"
        )]
        // SAFETY: the reset root issues these fixed controller/MMU parts
        // once. Successful bring-up checked the fitted density, mapped the
        // complete powered byte region and invalidated its data cache.
        // Consuming self permanently retires the only owner that can remap
        // it; no PSRAM reference has been issued before this one. Every u8
        // bit pattern is valid, and the mapping remains live through handoff.
        unsafe {
            core::slice::from_raw_parts_mut(mapped.virtual_start as *mut u8, mapped.len as usize)
        }
    }
}

impl<P: Placement, Q: Placement, R: Placement> oer_chips_family_boot::psram::PsramMemory
    for PsramRegisters<P, Q, R>
{
    const WINDOW: oer_chips_family_boot::mmu::MmuWindow = super::PSRAM_MMU_WINDOW;
}

/// The pads' drive strength.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_psram/device/esp_psram_impl_ap_oct.c:430`
/// (`mspi_timing_ll_pin_drv_set(2)`).
const PAD_DRIVE: U32<3> = U32::constant::<2>();

/// The cache's 32-bit address phase, as its length − 1.
/// SOURCE: ESP-IDF 4d80c1b2 `psram_ctrlr_ll.h:70-362`.
const ADDRESS_BITLEN: U32<6> = U32::constant::<31>();
/// The cache's 16-bit synchronous read and write commands, the lengths as
/// length − 1.
/// SOURCE: ESP-IDF 4d80c1b2 `psram_ctrlr_ll.h:70-362`.
const COMMAND_BITLEN: U32<4> = U32::constant::<15>();

/// The controllers' bus clock, DLL, pads, chip select and the cache's octal
/// DDR access.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:487-503`
/// (the bus divider: N = div − 1, H = div / 2 − 1, L = div − 1, or the
/// undivided clock), `:513-518` (the DLL), `:535-618` (chip select:
/// setup, hold, hold delay, split transfers), `:70-362` (the cache's
/// commands 0x0000/0x8080, 32-bit addresses, dummies, DDR, octal lines,
/// AXI and splices), `components/esp_hal_mspi/esp32s31/include/hal/mspi_ll.h:157-185`
/// (pad drive and the data strobe pad); esp-hal 1f646c5
/// `esp-hal/src/psram/oct_hex.rs:62-139,189-200,258-288` (the same words,
/// the cache's dummy lengths as the controller holds them).
impl<P: Placement, Q: Placement, R: Placement> PsramControllerRegisters
    for PsramRegisters<P, Q, R>
{
    fn set_bus_divider(&mut self, _: Access<'_>, divider: u8) {
        let (division, n, h) = if divider <= 1 {
            (
                oer_chips_esp32s31_pac::dictionaries::MspiClockDivision::Undivided,
                0,
                0,
            )
        } else {
            (
                oer_chips_esp32s31_pac::dictionaries::MspiClockDivision::Divided,
                divider - 1,
                divider / 2 - 1,
            )
        };
        self.memspi2.modify_sram_clk(|w| {
            w.set_sclk_equ_sysclk(division)
                .set_sclkcnt_n(n)
                .set_sclkcnt_h(h)
                .set_sclkcnt_l(n);
        });
        self.memspi3.modify_clock(|w| {
            w.set_clk_equ_sysclk(division)
                .set_clkcnt_n(n)
                .set_clkcnt_h(h)
                .set_clkcnt_l(n);
        });
    }

    fn enable_dll(&mut self, _: Access<'_>) {
        self.memspi2.modify_timing_cali(|w| {
            w.set_dll_timing_cali();
        });
        self.memspi2.modify_smem_timing_cali(|w| {
            w.set_dll_timing_cali();
        });
    }

    fn configure_pads(&mut self, _: Access<'_>) {
        let pins = &mut self.pins;
        pins.modify_psram_d_pin0(|w| {
            w.set_reg_psram_d_drv(PAD_DRIVE);
        });
        pins.modify_psram_q_pin0(|w| {
            w.set_reg_psram_q_drv(PAD_DRIVE);
        });
        pins.modify_psram_wp_pin0(|w| {
            w.set_reg_psram_wp_drv(PAD_DRIVE);
        });
        pins.modify_psram_hold_pin0(|w| {
            w.set_reg_psram_hold_drv(PAD_DRIVE);
        });
        pins.modify_psram_dq4_pin0(|w| {
            w.set_reg_psram_dq4_drv(PAD_DRIVE);
        });
        pins.modify_psram_dq5_pin0(|w| {
            w.set_reg_psram_dq5_drv(PAD_DRIVE);
        });
        pins.modify_psram_dq6_pin0(|w| {
            w.set_reg_psram_dq6_drv(PAD_DRIVE);
        });
        pins.modify_psram_dq7_pin0(|w| {
            w.set_reg_psram_dq7_drv(PAD_DRIVE);
        });
        pins.modify_psram_dqs_0_pin0(|w| {
            w.set_reg_psram_dqs_0_drv(PAD_DRIVE)
                .set_reg_psram_dqs_0_xpd();
        });
        pins.modify_psram_ck_pin0(|w| {
            w.set_reg_psram_ck_drv(PAD_DRIVE);
        });
        pins.modify_psram_cs_pin0(|w| {
            w.set_reg_psram_cs_drv(PAD_DRIVE);
        });
    }

    /// The chip select's setup and hold of four cycles and its hold delay of
    /// three, each field the cycles less one.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_psram/device/esp_psram_impl_ap_oct.c:55-58` (250 MHz:
    /// chip-select setup/hold 4, hold delay 3).
    fn set_chip_select_timing(&mut self, _: Access<'_>) {
        self.memspi2.modify_smem_ac(|w| {
            w.set_cs_setup()
                .set_cs_hold()
                .set_split_trans_en()
                .set_cs_setup_time(U32::constant::<{ 4 - 1 }>())
                .set_cs_hold_time(U32::constant::<{ 4 - 1 }>())
                .set_cs_hold_delay(U32::constant::<{ 3 - 1 }>());
        });
    }

    /// The cache's dummy cycle lengths: 34 bits on reads and 16 on writes,
    /// each field the bits less one.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_psram/device/esp_psram_impl_ap_oct.c:33-38` (250 MHz:
    /// dummy bits 34/16) and
    /// `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:130-150`
    /// (the fields hold the bit count minus one: 33 and 15).
    fn configure_cache_access(&mut self, _: Access<'_>) {
        let spi = &mut self.memspi2;
        spi.modify_cache_sctrl(|w| {
            w.set_cache_usr_saddr_4byte()
                .set_usr_wr_sram_dummy()
                .set_usr_rd_sram_dummy()
                .set_cache_sram_usr_rcmd()
                .set_sram_rdummy_cyclelen(U32::constant::<{ 34 - 1 }>())
                .set_sram_wdummy_cyclelen(U32::constant::<{ 16 - 1 }>())
                .set_sram_addr_bitlen(ADDRESS_BITLEN)
                .set_cache_sram_usr_wcmd()
                .set_sram_oct();
        });
        spi.modify_sram_cmd(|w| {
            w.set_sdin_oct()
                .set_sdout_oct()
                .set_saddr_oct()
                .set_scmd_oct()
                .set_sdummy_wout()
                .clear_sdin_hex()
                .clear_sdout_hex();
        });
        spi.modify_sram_drd_cmd(|w| {
            w.set_cache_sram_usr_rd_cmd_bitlen(COMMAND_BITLEN)
                .set_cache_sram_usr_rd_cmd_value(
                oer_chips_esp32s31_pac::spi_mem_s::sram_drd_cmd::CacheSramUsrRdCmdValue::SyncRead,
            );
        });
        spi.modify_sram_dwr_cmd(|w| {
            w.set_cache_sram_usr_wr_cmd_bitlen(COMMAND_BITLEN)
                .set_cache_sram_usr_wr_cmd_value(
                oer_chips_esp32s31_pac::spi_mem_s::sram_dwr_cmd::CacheSramUsrWrCmdValue::SyncWrite,
            );
        });
        spi.modify_ctrl1(|w| {
            w.set_ar_splice_en().set_aw_splice_en();
        });
        spi.modify_smem_ddr(|w| {
            w.set_var_dummy().clear_rdat_swp().clear_wdat_swp().set_en();
        });
        spi.modify_cache_fctrl(|w| {
            w.set_axi_req_en().clear_close_axi_inf_en();
        });
    }
}

/// The command port's first data word.
const FIRST_WORD: Index<16> = Index::constant::<0>();

/// The command port (`PSRAM_MSPI1`), with the effects of the ROM's
/// `esp_rom_spi_set_op_mode(3, OPI_DTR)` and `esp_rom_spi_cmd_config(3, …)`.
///
/// SOURCE(esp32s31): pinned rev0 ROM (esp-rom-elfs 20260528, SHA-256
/// a52ad751...ab87), Blobray function records of `esp_rom_spi_set_op_mode`
/// @0x2f811334 (mode 7: the default `esp_rom_spi_reset_rw_mode` with flag 0,
/// then `CTRL` octal command, address and data, fast read; `DDR` enabled,
/// its command DDR not disabled), `esp_rom_spi_reset_rw_mode` @0x2f811304
/// (flag 0: `CTRL`'s quad, dual, DIO, QIO and octal read modes and
/// `USER`'s write modes cleared) and `esp_rom_spi_cmd_config` @0x2f8114b6
/// (each phase enabled with its length − 1, or disabled with length 0;
/// the address written when an address phase is set; the data words not
/// read by the ROM beyond the 16 bits sent). Mode 7 is `OPI_DTR`: ESP-IDF
/// 4d80c1b2 `components/esp_rom/include/esp_rom_spiflash.h:24-37` and
/// `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:741`,
/// esp-hal 1f646c5 `esp-hal/src/psram/oct_hex.rs:332`. The chip select:
/// `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:859-861`
/// and esp-hal `oct_hex.rs:362-366` (chip select 1 the PSRAM's). The ROM's
/// four-byte address flag (`CACHE_FCTRL.CACHE_USR_ADDR_4BYTE`) also controls
/// user commands on this port: it must accompany a 32-bit address.
/// SOURCE: HW5_PSRAM_USER_ADDRESS_20261026, runs hw5-20261026-density-04/05;
/// /home/ermacv/dev/oer-notes/research/hw-psram-density.md;
/// `esp_rom_spi_cmd_config` @0x2f811516-0x2f811524 sets the flag for 32 bits.
impl<P: Placement, Q: Placement, R: Placement> PsramCommandRegisters for PsramRegisters<P, Q, R> {
    fn set_octal_ddr_mode(&mut self, _: Access<'_>) {
        let spi = &mut self.memspi3;
        spi.modify_ctrl(|w| {
            w.clear_fcmd_quad()
                .clear_fread_dual()
                .clear_fread_quad()
                .clear_fread_dio()
                .clear_fread_qio()
                .set_fdout_oct()
                .set_fdin_oct()
                .set_faddr_oct()
                .set_fcmd_oct()
                .set_fastrd_mode();
        });
        spi.modify_user(|w| {
            w.clear_fwrite_dual()
                .clear_fwrite_quad()
                .clear_fwrite_dio()
                .clear_fwrite_qio();
        });
        spi.modify_ddr(|w| {
            w.set_cmd_dis(oer_chips_esp32s31_pac::dictionaries::DdrCommandEdge::Dual)
                .set_en();
        });
    }

    /// A mode register command: a 16-bit opcode, a 32-bit address, then 16
    /// data bits out (a write) or 16 dummy and 16 data bits in (a read).
    /// Each phase is enabled with its length less one, or disabled with 0.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_psram/device/esp_psram_impl_ap_oct.c:27-31,156-174,189-206`
    /// (0x4040 read, 0xc0c0 write, 16-bit command and data, 32-bit address)
    /// and `:33-38` (register dummy 16 at 250 MHz).
    fn configure(&mut self, _: Access<'_>, command: PsramCommand) {
        let (opcode, address, output, input, dummy) = match command {
            PsramCommand::RegisterRead { address } => (
                0x4040,
                address,
                None,
                Some(U32::constant::<{ 16 - 1 }>()),
                Some(U32::constant::<{ 16 - 1 }>()),
            ),
            PsramCommand::RegisterWrite { address } => (
                0xc0c0,
                address,
                Some(U32::constant::<{ 16 - 1 }>()),
                None,
                None,
            ),
        };
        let spi = &mut self.memspi3;
        spi.modify_user2(|w| {
            w.set_usr_command_bitlen(U32::constant::<{ 16 - 1 }>())
                .set_usr_command_value(opcode);
        });
        spi.modify_user(|w| {
            w.set_usr_command()
                .set_usr_addr()
                .assign_usr_mosi(output.is_some())
                .assign_usr_miso(input.is_some())
                .assign_usr_dummy(dummy.is_some());
        });
        spi.modify_user1(|w| {
            w.set_usr_addr_bitlen(U32::constant::<{ 32 - 1 }>())
                .set_usr_dummy_cyclelen(dummy.unwrap_or(U32::constant::<0>()));
        });
        spi.modify_addr(|w| {
            w.set_usr_addr_value(address);
        });
        spi.modify_cache_fctrl(|w| {
            w.set_cache_usr_addr_4byte();
        });
        spi.modify_mosi_dlen(|w| {
            w.set_usr_mosi_dbitlen(output.unwrap_or(U32::constant::<0>()));
        });
        spi.modify_miso_dlen(|w| {
            w.set_usr_miso_dbitlen(input.unwrap_or(U32::constant::<0>()));
        });
    }

    fn set_output(&mut self, _: Access<'_>, word: u32) {
        self.memspi3.write_w(FIRST_WORD, word);
    }

    fn select_psram(&mut self, _: Access<'_>) {
        self.memspi3.modify_misc(|w| {
            w.set_cs1_dis(oer_chips_esp32s31_pac::spi1_mem_s::dictionaries::ChipSelect::Active)
                .set_cs0_dis(
                    oer_chips_esp32s31_pac::spi1_mem_s::dictionaries::ChipSelect::Disabled,
                );
        });
    }

    fn start(&mut self, _: Access<'_>) -> Result<(), Busy> {
        self.memspi3.start_cmd_usr().map_err(|_| Busy)
    }

    fn busy(&self, _: Access<'_>) -> bool {
        self.memspi3.cmd_usr_busy()
    }

    fn input(&self, _: Access<'_>) -> u32 {
        self.memspi3.read_w(FIRST_WORD).buf()
    }
}

/// The PSRAM MMU (`PSRAM_MSPI0`): an entry's index, then its content: the
/// physical page, the PSRAM access flag and the valid flag; a PSRAM entry
/// maps PSRAM alone, so a flash target is written invalid and reads back
/// otherwise.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_cache/esp32s31/include/hal/mmu_ll.h:321-344` and
/// `components/soc/esp32s31/include/soc/ext_mem_defs.h:59-76`; plaintext
/// PSRAM: `SENSITIVE` stays clear (esp-hal 1f646c5
/// `esp-hal/src/psram/oct_hex.rs:24-33`).
impl<P: Placement, Q: Placement, R: Placement> MmuRegisters for PsramRegisters<P, Q, R> {
    fn read_entry(&mut self, _: Access<'_>, index: u16) -> Option<MmuEntry> {
        self.memspi2.modify_mmu_item_index(|w| {
            w.set_mmu_item_index(u32::from(index));
        });
        let content = self.memspi2.read_mmu_item_content();
        (content.valid() && content.access_psram()).then(|| MmuEntry {
            target: MmuTarget::Psram,
            page: content.paddr().get(),
        })
    }

    fn write_entry(&mut self, _: Access<'_>, index: u16, entry: MmuEntry) {
        let page = match entry.target {
            MmuTarget::Psram => U32::new(entry.page).ok(),
            MmuTarget::Flash => None,
        };
        self.memspi2.modify_mmu_item_index(|w| {
            w.set_mmu_item_index(u32::from(index));
        });
        self.memspi2.modify_mmu_item_content(|w| {
            w.set_paddr(page.unwrap_or(U32::constant::<0>()))
                .set_access_psram()
                .assign_valid(page.is_some())
                .clear_sensitive();
        });
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a, 'b, 'c>
    PsramRegisters<
        oer_portable_mmio::Host<'a>,
        oer_portable_mmio::Host<'b>,
        oer_portable_mmio::Host<'c>,
    >
{
    /// The PSRAM owner over host memory from each instance's base.
    pub fn host(
        memspi2: &'a mut [u32],
        memspi3: &'b mut [u32],
        pins: &'c mut [u32],
    ) -> Result<Self, oer_portable_mmio::HostTooSmall> {
        Ok(Self {
            memspi2: Memspi2Psram::host(memspi2)?,
            memspi3: Memspi3Psram::host(memspi3)?,
            pins: IomuxMspiPsramPins::host(pins)?,
        })
    }
}
