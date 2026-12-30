ENTRY(_start)
SECTIONS {
  . = 0x2f000000;
  .text : { KEEP(*(.text.entry)) *(.text .text.*) *(.rodata .rodata.*) *(.srodata .srodata.*) . = ALIGN(4); }
  .pad : { KEEP(*(.pad)) }
  .data : { *(.data .data.* .sdata .sdata.*) }
  .bss (NOLOAD) : { *(.bss .bss.* .sbss .sbss.*) *(COMMON) }
  ASSERT(SIZEOF(.bss) == 0 && SIZEOF(.data) == 0, "the reader has no memory of its own")
  /DISCARD/ : { *(.eh_frame*) *(.comment) }
}
