/* Runtime image sections and their relocation/load contracts.

   No `KEEP`: an input stays when the image references it, and the link
   drops the rest. A `KEEP` is written only where the reader is outside the
   image and the linker cannot see it (the ROM or a loader, the hardware,
   another image, a host tool reading the ELF), on that reader's own
   section, with the reader named at its line. None is needed today: the
   boot stage word is referenced by its writers in both images. */
SECTIONS
{
  /* Retained memory holds the explicit records alone. The inputs that
     promise another use of it are refused here, one place, and asserted
     empty: executable and initialized RTC data (no relocation contract),
     RTC BSS (no reset entry clears it), ESP-IDF's `.dram2_uninit`, and
     `.noinit`/`.uninit`, which promise memory that survives a reset where
     stage two keeps such state only in `.retained.records`. */
  .retained.unsupported ORIGIN(RETAINED) (NOLOAD) :
  {
    __runtime_retained_unsupported_start = ABSOLUTE(.);
    *(.rtc_fast.literal .rtc_fast.literal.*);
    *(.rtc_fast.text .rtc_fast.text.*);
    *(.rtc_fast.data .rtc_fast.data.*);
    *(.dram2_uninit.bss .dram2_uninit.bss.* .dram2_uninit .dram2_uninit.*);
    *(.noinit .noinit.*);
    *(.uninit .uninit.*);
    *(.rtc_fast.bss .rtc_fast.bss.*);
    __runtime_retained_unsupported_end = ABSOLUTE(.);
  } > RETAINED

  .retained.records (NOLOAD) :
  {
    . = ALIGN(4);
    _rtc_fast_persistent_start = ABSOLUTE(.);
    *(.retained.records .retained.records.*);
    _rtc_fast_persistent_end = ABSOLUTE(.);
  } > RETAINED

  /* The boot's stage word, at the chip's fixed address: the bootstrap
     writes it stage by stage, the runtime after it has entered. */
  .retained.boot_stage BOOT_STAGE_WORD (NOLOAD) :
  {
    *(.retained.boot_stage);
  } > RETAINED

  .runtime.header ORIGIN(PSRAM) : ALIGN(4)
  {
    __runtime_image_start = ABSOLUTE(.);
    LONG(STAGE_TWO_MAGIC);         /* "STG2" little-endian marker */
    LONG(STAGE_TWO_ABI_VERSION);   /* bootstrap/runtime ABI version */
    LONG(__runtime_image_start);    /* required PSRAM load address */
    LONG(_runtime_start);           /* inherited-stack entry point */
    LONG(__runtime_payload_end);    /* initialized payload end VMA */
    /* The PSRAM BSS the bootstrap clears; runtime clears it again. */
    LONG(__runtime_data_bss_start);
    LONG(__runtime_data_bss_end);
    LONG(STAGE_TWO_HEADER_BYTES);  /* header size in bytes */
    LONG(__runtime_text_start);     /* executable range start */
    LONG(__runtime_text_end);       /* executable range end */
    /* One bit per hart with a task stack (`oer-staged-runtime-stacks.x`):
       the bootstrap opens a used secondary hart's instruction bus. */
    LONG(__runtime_used_harts);
    __runtime_payload_crc32 = ABSOLUTE(.);
    LONG(0);                       /* host packer writes payload CRC-32 */
  } > PSRAM

  /* MTVT's first table requires 256-byte alignment; leave at most 255
     bytes between the stacks and code, outside either allocation. */
  .isr.text ALIGN(ADDR(.isr.stack) + SIZEOF(.isr.stack), 256) :
    AT(ALIGN(LOADADDR(.runtime.header) + SIZEOF(.runtime.header), 64))
  {
    __runtime_isr_start = ABSOLUTE(.);
    *(.trap .trap.*);
    *(.isr.text .isr.text.*);
    *(.flash.critical.text .flash.critical.text.*);
    *(.rwtext .rwtext.*);
    /* The image linker adds strict code selected by interrupt, exception
       and panic analysis through this generated fragment. */
    INCLUDE strict-text.x
    . = ALIGN(4);
    __runtime_isr_end = ABSOLUTE(.);
  } > SRAM
  __runtime_isr_load_start = LOADADDR(.isr.text);
  __runtime_isr_load_end = LOADADDR(.isr.text) + SIZEOF(.isr.text);

  /* Hot code: a function marked `#[hot(N)]` (oer-portable-hot) has an
     input section of its own, `.hot.<N>.text.*`. The image linker writes
     hot-text.x from the image's `hot` level: an output section
     `.hot.<N>.text` a level the image takes, here in SRAM, each following
     this one's load offset. The levels it does not take fall into `.text`
     by the rule there. This script names no module and no level. */
  .hot.text ALIGN(ADDR(.isr.text) + SIZEOF(.isr.text), 64) :
    AT(ALIGN(LOADADDR(.isr.text) + SIZEOF(.isr.text), 64))
  {
    __runtime_hot_text_start = ABSOLUTE(.);
  } > SRAM
  INCLUDE hot-text.x
  .hot.end :
  {
    . = ALIGN(4);
    __runtime_hot_text_end = ABSOLUTE(.);
  } > SRAM
  __runtime_hot_text_load_start = LOADADDR(.hot.text);
  __runtime_hot_text_load_end = LOADADDR(.hot.end);

  /* The read-only data the strict code of hardware handlers and of the
     terminal path reaches, by whole input sections: the image linker
     writes strict-rodata.x from its analysis of the first link. Apart from
     `.critical.data` so that it stays read-only (what reads it as a
     constant, a jump table, needs that). It opens the critical range the
     runtime copies before interrupts are enabled; `.critical.data` follows
     it at the same offset in both its address and its load address. */
  .critical.rodata ALIGN(__runtime_hot_text_end, 64) :
    AT(ALIGN(__runtime_hot_text_load_end, 64))
  {
    __runtime_critical_data_start = ABSOLUTE(.);
    INCLUDE strict-rodata.x
  } > SRAM

  /* Explicit ISR/flash-safe constants and initialized interrupt-owned state.
     Runtime copies this range before interrupts are enabled. */
  .critical.data ALIGN(ADDR(.critical.rodata) + SIZEOF(.critical.rodata), 64) :
    AT(LOADADDR(.critical.rodata)
       + (ALIGN(ADDR(.critical.rodata) + SIZEOF(.critical.rodata), 64)
          - ADDR(.critical.rodata)))
  {
    *(.isr.rodata .isr.rodata.*);
    *(.flash.critical.rodata .flash.critical.rodata.*);
    *(.data.critical .data.critical.*);
    *(.critical.data .critical.data.*);
    *(.flash.critical.data .flash.critical.data.*);
    /* The data the strict code of hardware handlers and of the terminal
       path reaches, by whole input sections: the image linker writes
       strict-data.x from its analysis of the first link. */
    INCLUDE strict-data.x
    . = ALIGN(4);
    __runtime_critical_data_end = ABSOLUTE(.);
  } > SRAM
  __runtime_critical_data_load_start = LOADADDR(.critical.rodata);
  __runtime_critical_data_load_end = LOADADDR(.critical.data) + SIZEOF(.critical.data);

  .critical.bss ALIGN(ADDR(.critical.data) + SIZEOF(.critical.data), 64) (NOLOAD) :
    AT(ALIGN(ADDR(.critical.data) + SIZEOF(.critical.data), 64))
  {
    __runtime_critical_bss_start = ABSOLUTE(.);
    *(.critical.bss .critical.bss.*);
    *(.flash.critical.bss .flash.critical.bss.*);
    /* Their zero-filled sections (strict-bss.x). */
    INCLUDE strict-bss.x
    . = ALIGN(64);
    __runtime_critical_bss_end = ABSOLUTE(.);
  } > SRAM

  .dma.data ALIGN(ADDR(.critical.bss) + SIZEOF(.critical.bss), 64) :
    AT(ALIGN(__runtime_critical_data_load_end, 64))
  {
    __runtime_dma_data_start = ABSOLUTE(.);
    *(.dma.data .dma.data.*);
    . = ALIGN(4);
    __runtime_dma_data_end = ABSOLUTE(.);
  } > SRAM
  __runtime_dma_data_load_start = LOADADDR(.dma.data);
  __runtime_dma_data_load_end = LOADADDR(.dma.data) + SIZEOF(.dma.data);

  .dma.bss ALIGN(ADDR(.dma.data) + SIZEOF(.dma.data), 64) (NOLOAD) :
    AT(ALIGN(ADDR(.dma.data) + SIZEOF(.dma.data), 64))
  {
    __runtime_dma_bss_start = ABSOLUTE(.);
    *(.dma.bss .dma.bss.*);
    . = ALIGN(64);
    __runtime_dma_bss_end = ABSOLUTE(.);
  } > SRAM

  /* Put ordinary code directly after the SRAM exception load image. VMA and
     LMA are identical for both Flash-XIP and relocated-PSRAM code, keeping
     objcopy's flat payload contiguous. */
  .text ALIGN(__runtime_dma_data_load_end, 256) : ALIGN(64)
  {
    __runtime_text_start = ABSOLUTE(.);
    *(.text._start);
    *(.text.runtime_trap);
    *(.text.instruction_stream);
    *(.text .text.*);
    /* Hot code of the levels the image does not take (hot-text.x). */
    *(.hot.*.text.*);
    *(.init .init.*);
    __runtime_text_end = ABSOLUTE(.);
  } > PSRAM

  .rodata : ALIGN(16)
  {
    *(.rodata .rodata.*);
    *(.srodata .srodata.*);
    *(.espressif.metadata .espressif.metadata.*);
  } > PSRAM

  .data ALIGN(ADDR(.rodata) + SIZEOF(.rodata), 16) :
    AT(ALIGN(LOADADDR(.rodata) + SIZEOF(.rodata), 16))
  {
    __runtime_data_start = ABSOLUTE(.);
    __global_pointer$ = . + 0x800;
    *(.sdata .sdata.*);
    *(.rwdata .rwdata.*);
    *(.data .data.*);
    . = ALIGN(16);
    __runtime_data_end = ABSOLUTE(.);
  } > PSRAM
  __runtime_data_load_start = LOADADDR(.data);
  __runtime_data_load_end = LOADADDR(.data) + SIZEOF(.data);

  /* PSRAM code is exposed through MMU pages. Keep even a small
     runtime backed by one complete page; otherwise the bootstrap can hand
     execution to an address whose final cache/MMU page is only partially
     represented by the relocated payload. Larger radio images keep their
     natural size instead of being rounded up on every build. */
  .runtime.payload_end ALIGN(__runtime_data_load_end, 16) : ALIGN(16)
  {
    . = MAX(., ORIGIN(PSRAM) + MMU_PAGE_BYTES - 1);
    /* Keep one real byte after the final alignment. llvm-objcopy emits flat
       binaries from section contents, so an empty trailing alignment gap
       would otherwise be omitted from the embedded payload. */
    BYTE(0);
    __runtime_payload_end = ABSOLUTE(.);
  } > PSRAM

  /* `__runtime_bss_after` is the generated stack placement's: the
     stacks' end where they lie in PSRAM, else the payload's end. */
  .bss ALIGN(__runtime_bss_after, 64) (NOLOAD) :
  {
    __runtime_data_bss_start = ABSOLUTE(.);
    _bss_start = ABSOLUTE(.);
    *(.sbss .sbss.*);
    *(.bss .bss.*);
    *(COMMON);
    . = ALIGN(16);
    __runtime_data_bss_end = ABSOLUTE(.);
    _bss_end = ABSOLUTE(.);
  } > PSRAM

  __runtime_bss_start = __runtime_data_bss_start;
  __runtime_bss_end = __runtime_data_bss_end;
  __runtime_image_end = __runtime_data_bss_end;
  __sbss = __runtime_data_bss_start;
  __ebss = __runtime_data_bss_end;

  _dram_data_start = SRAM_ORIGIN;

  /* Metadata that occupies no memory: debug information, the toolchain
     comment, the RISC-V attributes and the compiler's frame records
     (`-Z emit-stack-sizes`, which the stack gate reads). Named so that
     `--orphan-handling=error` refuses every other unplaced section. */
  .comment 0 (INFO) : { *(.comment) }
  .stack_sizes 0 (INFO) : { *(.stack_sizes) }
  .riscv.attributes 0 (INFO) : { *(.riscv.attributes) }
  .debug_abbrev 0 : { *(.debug_abbrev) }
  .debug_info 0 : { *(.debug_info) }
  .debug_line 0 : { *(.debug_line) }
  .debug_loc 0 : { *(.debug_loc) }
  .debug_ranges 0 : { *(.debug_ranges) }
  .debug_str 0 : { *(.debug_str) }
  .debug_frame 0 : { *(.debug_frame) }
  .debug_line_str 0 : { *(.debug_line_str) }
  .debug_loclists 0 : { *(.debug_loclists) }
  .debug_rnglists 0 : { *(.debug_rnglists) }
  .debug_str_offsets 0 : { *(.debug_str_offsets) }
  .debug_addr 0 : { *(.debug_addr) }
  .debug_pubnames 0 : { *(.debug_pubnames) }
  .debug_pubtypes 0 : { *(.debug_pubtypes) }
  .symtab 0 : { *(.symtab) }
  .strtab 0 : { *(.strtab) }
  .shstrtab 0 : { *(.shstrtab) }

  /DISCARD/ :
  {
    *(.eh_frame .eh_frame.*);
    *(.eh_frame_hdr);
  }
}

ASSERT(__runtime_payload_end <= ORIGIN(PSRAM) + LENGTH(PSRAM),
       "runtime initialized payload does not fit PSRAM");
/* Stage two's entry does not clear retained memory (the bootloader and ROM
   may leave anything there), copies nothing into it and keeps state across a
   reset only in its records. */
ASSERT(SIZEOF(.retained.unsupported) == 0,
       "stage two places nothing in retained memory but .retained.records");
/* ESP-IDF keeps the tail of the retained memory as lp_reserved_seg
 * (RESERVE_RTC_MEM); the chip layout states its size for the bootloader
 * this platform boots through. Runtime RTC-fast data grows up from ORIGIN
 * and must stay below the boot's stage word, which lies just below it. */
ASSERT(_rtc_fast_persistent_end <= BOOT_STAGE_WORD,
       "runtime RTC-fast data reaches the boot's stage word");
ASSERT(BOOT_STAGE_WORD + 4 <= ORIGIN(RETAINED) + LENGTH(RETAINED) - RETAINED_RESERVED_TAIL,
       "the boot's stage word reaches ESP-IDF's reserved LP RAM tail");
ASSERT(SIZEOF(.retained.boot_stage) <= 4, "the boot's stage word is one word");
ASSERT(__runtime_data_bss_end <= ORIGIN(PSRAM) + LENGTH(PSRAM),
       "runtime data/BSS does not fit PSRAM");
ASSERT(__runtime_data_load_start >= ORIGIN(PSRAM) &&
       __runtime_data_load_end <= ORIGIN(PSRAM) + LENGTH(PSRAM),
       "runtime initialized data load image is outside payload");
ASSERT(__runtime_isr_end <= ORIGIN(SRAM) + LENGTH(SRAM),
       "runtime interrupt code does not fit internal SRAM");
ASSERT(__runtime_hot_text_end <= ORIGIN(SRAM) + LENGTH(SRAM),
       "runtime hot code does not fit internal SRAM");
ASSERT(__runtime_critical_data_end <= ORIGIN(SRAM) + LENGTH(SRAM),
       "runtime initialized interrupt state does not fit internal SRAM");
ASSERT(__runtime_critical_bss_end <= ORIGIN(SRAM) + LENGTH(SRAM),
       "runtime critical state does not fit low internal SRAM");
ASSERT(__runtime_dma_data_end <= ORIGIN(SRAM) + LENGTH(SRAM),
       "runtime initialized DMA state does not fit internal SRAM");
ASSERT(__runtime_dma_bss_end <= ORIGIN(SRAM) + LENGTH(SRAM),
       "runtime DMA storage does not fit internal SRAM");
/* The chip's check of DMA storage against its DMA window (dma-window.x,
   generated from the register model): all DMA storage, `.dma.data` and
   `.dma.bss`, lies inside the window, at no address the DMA hardware reads
   with zero low bits, which the hardware reads as the end of its list. This
   is the proof the HAL's placement constructor relies on. A chip whose model
   names no DMA window holds no DMA storage. */
INCLUDE dma-window.x
ASSERT((__runtime_isr_load_start & 3) == 0 &&
       ((__runtime_isr_end - __runtime_isr_start) & 3) == 0,
       "runtime interrupt copy must be word aligned");
ASSERT(LOADADDR(.hot.end) - ADDR(.hot.end) ==
       LOADADDR(.hot.text) - ADDR(.hot.text),
       "runtime hot code must load as one copy");
ASSERT((__runtime_hot_text_load_start & 3) == 0 &&
       ((__runtime_hot_text_end - __runtime_hot_text_start) & 3) == 0,
       "runtime hot-text copy must be word aligned");
ASSERT((__runtime_dma_bss_start & 3) == 0 &&
       ((__runtime_dma_bss_end - __runtime_dma_bss_start) & 3) == 0,
       "runtime DMA BSS must be word aligned");
ASSERT((__runtime_critical_bss_start & 3) == 0 &&
       ((__runtime_critical_bss_end - __runtime_critical_bss_start) & 3) == 0,
       "runtime critical BSS must be word aligned");
ASSERT((__runtime_critical_data_load_start & 3) == 0 &&
       ((__runtime_critical_data_end - __runtime_critical_data_start) & 3) == 0,
       "runtime initialized interrupt state copy must be word aligned");
ASSERT((__runtime_dma_data_load_start & 3) == 0 &&
       ((__runtime_dma_data_end - __runtime_dma_data_start) & 3) == 0,
       "runtime initialized DMA state copy must be word aligned");
ASSERT(SIZEOF(.runtime.header) == STAGE_TWO_HEADER_BYTES,
       "stage-two header does not match the platform layout");
ASSERT(_runtime_start >= __runtime_text_start && _runtime_start < __runtime_text_end,
       "runtime entry point is outside executable text");

