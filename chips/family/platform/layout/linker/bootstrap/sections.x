/* The ESP image loader places initialized SRAM segments at their linked
   addresses. Reset clears BSS only; noinit and retained memory are preserved. */
/* No `KEEP` here or in flash-sections.x: an input stays when the image
   references it. What a reader outside the image reads is held at its
   source by `#[used]`: the application descriptor (`.flash.appdesc`, read
   by the second-stage loader), the stage-two payload and the flash tuning
   reference (read through their boundary symbols). A `KEEP` is written
   only where that does not hold, with the reader named at its line.

   An alignment is written only where a reader of the address needs it, by
   the name of its owner's fact (the layout passes each by `--defsym`):
   IMAGE_SEGMENT_ALIGNMENT_BYTES where a loaded segment starts (the image
   format), ENTRY_LOOP_STEP_BYTES at a span the entry's clear zeroes (its
   step), STACK_ALIGNMENT_BYTES at the stack's top (the psABI). Every other
   section takes its inputs' own alignment. */
SECTIONS {
  .text : ALIGN(IMAGE_SEGMENT_ALIGNMENT_BYTES) {
    __bootstrap_text_start = ABSOLUTE(.);
    *(.init .init.*);
    __bootstrap_trap_start = ABSOLUTE(.);
    *(.trap .trap.*);
    *(.rwtext .rwtext.* .rwtext.literal .rwtext.literal.*);
    /* Cache suspension and flash tuning call across crate boundaries.
       A caller's section attribute does not place its out-of-line callees. */
    *(.text .text.* .literal .literal.*);
    __bootstrap_text_end = ABSOLUTE(.);
  } > SRAM

  .data : ALIGN(IMAGE_SEGMENT_ALIGNMENT_BYTES) {
    __bootstrap_data_start = ABSOLUTE(.);
    /* SOURCE: RISC-V ELF psABI, global-pointer relaxation: signed 12-bit offsets. */
    __global_pointer$ = . + 0x800;
    *(.sdata .sdata.* .data .data.* .data1);
    *(.critical.data .critical.data.*);
    __bootstrap_data_end = ABSOLUTE(.);
  } > SRAM

  /* Constants, vtables and compiler-generated tables may be read while
     instruction fetch is suspended, including from a failure path. */
  .rodata : ALIGN(IMAGE_SEGMENT_ALIGNMENT_BYTES) {
    *(.rodata .rodata.* .srodata .srodata.* .rodata_wlog_*.*);
  } > SRAM

  .bss (NOLOAD) : ALIGN(ENTRY_LOOP_STEP_BYTES) {
    __bootstrap_bss_start = ABSOLUTE(.);
    *(.sbss .sbss.* .bss .bss.* COMMON);
    *(.critical.bss .critical.bss.*);
    . = ALIGN(ENTRY_LOOP_STEP_BYTES);
    __bootstrap_bss_end = ABSOLUTE(.);
  } > SRAM

  .stack (NOLOAD) : {
    __bootstrap_stack_bottom = ABSOLUTE(.);
    . = ORIGIN(SRAM) + LENGTH(SRAM);
    __bootstrap_stack_top = ABSOLUTE(.);
  } > SRAM

  .retained.records RETAINED_ORIGIN (NOLOAD) : {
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
    __bootstrap_unsupported_start = ABSOLUTE(.);
    *(.psram.text .psram.text.* .psram.rodata .psram.rodata.*);
    *(.psram.data .psram.data.* .psram.bss .psram.bss.* .psram.noinit .psram.noinit.*);
    *(.dram2_uninit .dram2_uninit.*);
    *(.rtc_fast.bss .rtc_fast.bss.* .rtc_fast.data .rtc_fast.data.*);
    *(.rtc_fast.text .rtc_fast.text.* .rtc_fast.literal .rtc_fast.literal.*);
    *(.noinit .noinit.*);
    __bootstrap_unsupported_end = ABSOLUTE(.);
  } > PSRAM
}

INCLUDE "bootstrap/flash-sections.x"
SECTIONS {
  .eh_frame : { *(.eh_frame .eh_frame.*); } > FLASH_XIP
  .eh_frame_hdr : { *(.eh_frame_hdr); } > FLASH_XIP
  .metadata : { *(.esp.metadata .esp.metadata.*); } > FLASH_XIP
  /DISCARD/ : { *(.comment .note .note.*); }
}

ASSERT(SIZEOF(.unsupported) == 0,
       "the bootstrap places nothing in PSRAM, which stage two owns, nor in .noinit");
ASSERT(ADDR(.rodata) + SIZEOF(.rodata) <= SECOND_STAGE_LOADER_START,
       "a loaded bootstrap SRAM segment reaches the second-stage loader");
ASSERT(__bootstrap_stack_top > __bootstrap_stack_bottom, "the bootstrap has no stack space");
ASSERT((__bootstrap_stack_top % STACK_ALIGNMENT_BYTES) == 0,
       "the bootstrap's stack top is not on the psABI's stack alignment");
ASSERT(ADDR(.retained.records) + SIZEOF(.retained.records) <= BOOT_STAGE_WORD,
       "the bootstrap's retained records reach the boot's stage word");
ASSERT(SIZEOF(.retained.boot_stage) <= 4, "the boot's stage word is one word");
