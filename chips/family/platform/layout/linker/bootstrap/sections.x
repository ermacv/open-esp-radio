/* The ESP image loader places initialized SRAM segments at their linked
   addresses. Reset clears BSS only; noinit and retained memory are preserved. */
/* No `KEEP` here or in flash-sections.x: an input stays when the image
   references it. What a reader outside the image reads is held at its
   source by `#[used]`: the application descriptor (`.flash.appdesc`, read
   by the second-stage loader), the stage-two payload and the flash tuning
   reference (read through their boundary symbols). A `KEEP` is written
   only where that does not hold, with the reader named at its line. */
SECTIONS {
  .text : ALIGN(4) {
    _rwtext_start = ABSOLUTE(.);
    *(.init .init.*);
    _trap_section_origin = ABSOLUTE(.);
    *(.trap .trap.*);
    *(.rwtext .rwtext.* .rwtext.literal .rwtext.literal.*);
    /* Cache suspension and flash tuning call across crate boundaries.
       A caller's section attribute does not place its out-of-line callees. */
    *(.text .text.* .literal .literal.*);
    . = ALIGN(4);
    _rwtext_end = ABSOLUTE(.);
  } > SRAM

  .code_bench.iram (NOLOAD) : ALIGN(64) {
    __code_bench_iram_start = ABSOLUTE(.);
    . += __code_bench_flash_end - __code_bench_flash_start;
    __code_bench_iram_end = ABSOLUTE(.);
  } > SRAM

  .data : ALIGN(4) {
    _data_start = ABSOLUTE(.);
    /* SOURCE: RISC-V ELF psABI, global-pointer relaxation: signed 12-bit offsets. */
    __global_pointer$ = . + 0x800;
    *(.sdata .sdata.* .data .data.* .data1);
    *(.critical.data .critical.data.*);
    . = ALIGN(4);
    _data_end = ABSOLUTE(.);
  } > SRAM
  _dram_data_start = _data_start;

  /* Constants, vtables and compiler-generated tables may be read while
     instruction fetch is suspended, including from a failure path. */
  .rodata : ALIGN(4) {
    *(.rodata .rodata.* .srodata .srodata.* .rodata_wlog_*.*);
    . = ALIGN(4);
  } > SRAM

  .bss (NOLOAD) : ALIGN(4) {
    _bss_start = ABSOLUTE(.);
    *(.sbss .sbss.* .bss .bss.* COMMON);
    *(.critical.bss .critical.bss.*);
    . = ALIGN(4);
    _bss_end = ABSOLUTE(.);
  } > SRAM

  .stack (NOLOAD) : ALIGN(16) {
    _stack_end = ABSOLUTE(.);
    . = ORIGIN(SRAM) + LENGTH(SRAM);
    _stack_start = ABSOLUTE(.);
  } > SRAM

  .retained.records RETAINED_ORIGIN (NOLOAD) : ALIGN(4) {
    *(.retained.records .retained.records.*);
  } > RETAINED

  /* The boot's stage word, at the chip's fixed address: the bootstrap
     writes it stage by stage, the runtime after it has entered. */
  .retained.boot_stage BOOT_STAGE_WORD (NOLOAD) : {
    *(.retained.boot_stage);
  } > RETAINED

  /* What the bootstrap refuses, asserted empty: PSRAM, which stage two
     owns; ESP-IDF's `.dram2_uninit` and RTC inputs; and `.noinit`, which
     promises memory that survives a reset, retained memory's alone. */
  .unsupported (NOLOAD) : {
    *(.psram.text .psram.text.* .psram.rodata .psram.rodata.*);
    *(.psram.data .psram.data.* .psram.bss .psram.bss.* .psram.noinit .psram.noinit.*);
    *(.dram2_uninit .dram2_uninit.*);
    *(.rtc_fast.bss .rtc_fast.bss.* .rtc_fast.data .rtc_fast.data.*);
    *(.rtc_fast.text .rtc_fast.text.* .rtc_fast.literal .rtc_fast.literal.*);
    *(.noinit .noinit.*);
  } > PSRAM
}

INCLUDE "bootstrap/flash-sections.x"
SECTIONS {
  .eh_frame : ALIGN(4) { *(.eh_frame .eh_frame.*); } > FLASH_XIP
  .eh_frame_hdr : ALIGN(4) { *(.eh_frame_hdr); } > FLASH_XIP
  .metadata : { *(.esp.metadata .esp.metadata.*); } > FLASH_XIP
  /DISCARD/ : { *(.comment .note .note.*); }
}

ASSERT(SIZEOF(.unsupported) == 0,
       "the bootstrap places nothing in PSRAM, which stage two owns, nor in .noinit");
ASSERT(ADDR(.rodata) + SIZEOF(.rodata) <= SECOND_STAGE_LOADER_START,
       "a loaded bootstrap SRAM segment reaches the second-stage loader");
ASSERT(_stack_start > _stack_end, "the bootstrap has no stack space");
ASSERT(ADDR(.retained.records) + SIZEOF(.retained.records) <= BOOT_STAGE_WORD,
       "the bootstrap's retained records reach the boot's stage word");
ASSERT(SIZEOF(.retained.boot_stage) <= 4, "the boot's stage word is one word");
