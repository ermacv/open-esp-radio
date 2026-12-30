//! The words of the two flash controllers a record keeps, in one list each:
//! the image reads them by it and the host names them by it, so a value and
//! its name cannot part.
//!
//! Each list holds every word the register model admits to a record
//! (`record-words`), in the order of the offsets, an array's elements one by
//! one. Left out by name: the interrupt, reject and error words that clear on
//! a write, the manual encryption's words (`SPI_MEM_XTS_*` from `0x300` to
//! `0x35c`) and the MMU's content, which `flash-reset/read-mmu` reads. A word
//! with a trigger bit is kept by its fields ([`Words`](crate::Words)).

/// SPI0's recorded words: `$each! { read_…(); … }`, each the PAC reader of
/// `spi-mem-c`'s `Controller`, an array's with its index.
#[macro_export]
macro_rules! cache_side_words {
    ($each:ident) => {
        $each! {
            read_spi_mem_cmd();
            read_addr();
            read_spi_mem_ctrl();
            read_spi_mem_clock();
            read_spi_mem_user();
            read_spi_mem_user1();
            read_spi_mem_user2();
            read_word_0024_opaque();
            read_word_0028_opaque();
            read_spi_mem_rd_status();
            read_spi_mem_misc();
            read_spi_mem_cache_fctrl();
            read_spi_mem_cache_sctrl();
            read_spi_mem_sram_cmd();
            read_spi_mem_sram_drd_cmd();
            read_spi_mem_sram_dwr_cmd();
            read_spi_mem_sram_clk();
            read_spi_mem_fsm();
            read_spi_mem_int_ena();
            read_spi_mem_int_st();
            read_spi_mem_ddr();
            read_spi_smem_ddr();
            read_spi_mem_dll_dly_db();
            read_spi_mem_dll_db_st0();
            read_spi_mem_dll_db_st1();
            read_spi_fmem_pms_attr(0);
            read_spi_fmem_pms_attr(1);
            read_spi_fmem_pms_attr(2);
            read_spi_fmem_pms_attr(3);
            read_spi_fmem_pms_addr(0);
            read_spi_fmem_pms_addr(1);
            read_spi_fmem_pms_addr(2);
            read_spi_fmem_pms_addr(3);
            read_spi_fmem_pms_size(0);
            read_spi_fmem_pms_size(1);
            read_spi_fmem_pms_size(2);
            read_spi_fmem_pms_size(3);
            read_spi_smem_pms_attr(0);
            read_spi_smem_pms_attr(1);
            read_spi_smem_pms_attr(2);
            read_spi_smem_pms_attr(3);
            read_spi_smem_pms_addr(0);
            read_spi_smem_pms_addr(1);
            read_spi_smem_pms_addr(2);
            read_spi_smem_pms_addr(3);
            read_spi_smem_pms_size(0);
            read_spi_smem_pms_size(1);
            read_spi_smem_pms_size(2);
            read_spi_smem_pms_size(3);
            read_spi_mem_ecc_ctrl();
            read_spi_mem_ecc_err_addr();
            read_spi_smem_ecc_ctrl();
            read_spi_smem_axi_addr_ctrl();
            read_spi_mem_axi_err_resp_en();
            read_spi_mem_din_mode();
            read_spi_mem_din_num();
            read_spi_mem_dout_mode();
            read_spi_smem_timing_cali();
            read_spi_smem_din_mode();
            read_spi_smem_din_num();
            read_spi_smem_dout_mode();
            read_spi_smem_ac();
            read_spi_mem_clock_gate();
            read_spi_mem_nand_flash_en();
            read_spi_mem_nand_flash_sr_addr0();
            read_spi_mem_nand_flash_sr_din0();
            read_spi_mem_nand_flash_cfg_data0();
            read_spi_mem_nand_flash_cfg_data1();
            read_spi_mem_nand_flash_cfg_data2();
            read_spi_mem_nand_flash_cmd_lut0();
            read_nand_flash_cmd_lut1();
            read_nand_flash_cmd_lut2();
            read_nand_flash_cmd_lut3();
            read_nand_flash_cmd_lut4();
            read_nand_flash_cmd_lut5();
            read_nand_flash_cmd_lut6();
            read_nand_flash_cmd_lut7();
            read_nand_flash_cmd_lut8();
            read_nand_flash_cmd_lut9();
            read_nand_flash_cmd_lut10();
            read_nand_flash_cmd_lut11();
            read_nand_flash_cmd_lut12();
            read_nand_flash_cmd_lut13();
            read_nand_flash_cmd_lut14();
            read_nand_flash_cmd_lut15();
            read_spi_mem_nand_flash_spi_seq0();
            read_nand_flash_spi_seq1();
            read_nand_flash_spi_seq2();
            read_nand_flash_spi_seq3();
            read_nand_flash_spi_seq4();
            read_nand_flash_spi_seq5();
            read_nand_flash_spi_seq6();
            read_nand_flash_spi_seq7();
            read_nand_flash_spi_seq8();
            read_nand_flash_spi_seq9();
            read_nand_flash_spi_seq10();
            read_nand_flash_spi_seq11();
            read_nand_flash_spi_seq12();
            read_nand_flash_spi_seq13();
            read_nand_flash_spi_seq14();
            read_nand_flash_spi_seq15();
            read_nand_flash_spi_seq16();
            read_nand_flash_spi_seq17();
            read_nand_flash_spi_seq18();
            read_nand_flash_spi_seq19();
            read_nand_flash_spi_seq20();
            read_nand_flash_spi_seq21();
            read_nand_flash_spi_seq22();
            read_nand_flash_spi_seq23();
            read_nand_flash_spi_seq24();
            read_nand_flash_spi_seq25();
            read_nand_flash_spi_seq26();
            read_nand_flash_spi_seq27();
            read_nand_flash_spi_seq28();
            read_nand_flash_spi_seq29();
            read_nand_flash_spi_seq30();
            read_nand_flash_spi_seq31();
            read_spi_mem_mmu_item_index();
            read_spi_mem_mmu_power_ctrl();
            read_spi_mem_dpa_ctrl();
            read_spi_mem_xts_pseudo_round_conf();
            read_spi_mem_registerrnd_eco_high();
            read_spi_mem_registerrnd_eco_low();
            read_spi_mem_date();
        }
    };
}

/// SPI1's recorded words, as [`cache_side_words`]: the readers of
/// `spi1-mem-c`'s `CommandPort`.
#[macro_export]
macro_rules! command_port_words {
    ($each:ident) => {
        $each! {
            read_cmd();
            read_addr();
            read_ctrl();
            read_ctrl1();
            read_clock();
            read_user();
            read_user1();
            read_user2();
            read_mosi_dlen();
            read_miso_dlen();
            read_rd_status();
            read_misc();
            read_tx_crc();
            read_cache_fctrl();
            read_w(0);
            read_w(1);
            read_w(2);
            read_w(3);
            read_w(4);
            read_w(5);
            read_w(6);
            read_w(7);
            read_w(8);
            read_w(9);
            read_w(10);
            read_w(11);
            read_w(12);
            read_w(13);
            read_w(14);
            read_w(15);
            read_flash_waiti_ctrl();
            read_flash_sus_ctrl();
            read_flash_sus_cmd();
            read_sus_status();
            read_flash_waiti_ctrl1();
            read_int_ena();
            read_int_st();
            read_ddr();
            read_timing_cali();
            read_clock_gate();
            read_date();
        }
    };
}

/// A recorded word's name: its reader without `read_`, and its index in an
/// array.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WordName {
    pub reader: &'static str,
    pub index: Option<u8>,
}

macro_rules! names {
    ($($reader:ident($($index:literal)?);)*) => {
        &[$(WordName {
            reader: stringify!($reader),
            index: names!(@index $($index)?),
        }),*]
    };
    (@index) => { None };
    (@index $index:literal) => { Some($index) };
}

/// The names of SPI0's recorded words, in the record's order.
pub const CACHE_SIDE: &[WordName] = cache_side_words!(names);
/// The names of SPI1's recorded words, in the record's order.
pub const COMMAND_PORT: &[WordName] = command_port_words!(names);
