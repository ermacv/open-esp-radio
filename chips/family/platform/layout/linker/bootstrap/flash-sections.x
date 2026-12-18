/* Flash-mapped metadata, constants and relocation payloads owned by bootstrap. */
SECTIONS {
  .flash.appdesc : ALIGN(IMAGE_SEGMENT_ALIGNMENT_BYTES)
  {
      *(.flash.appdesc);
      *(.flash.appdesc.*);
  } > FLASH_XIP

  .payload.rodata : ALIGN(IMAGE_SEGMENT_ALIGNMENT_BYTES)
  {
    /* The stage-two image is carried as ordinary Flash rodata and copied to
       PSRAM after external-memory initialization, byte by byte. */
    __bootstrap_payload_start = ABSOLUTE(.);
    *(.psram.runtime.payload);
    __bootstrap_payload_end = ABSOLUTE(.);

  } > FLASH_XIP

  /* SOURCE: ESP-IDF 9a97f6c54ec638111ce55cd36581b3c192f15207,
     bootloader_support/src/bootloader_utility.c:800-849. The S31 loader
     requires two mapped ESP segments in the shared D/I window, without
     requiring executable flash. Keep the real tuning source disjoint from
     the stage-two payload; the packer merges adjacent ELF sections.
     The encoded-image audit checks the loader contract in chip facts. */
  .flash_tuning.reference ALIGN(MMU_PAGE_BYTES) + IMAGE_SEGMENT_HEADER_BYTES :
  {
    /* Flash::tune_120mhz consumes cold XIP pages. Runtime copying happens
       first, so keep a disjoint page-aligned reference span for the sweep.
       A chip whose bootstrap does not tune Flash keeps it empty. */
    . = ALIGN(FLASH_TUNING_PAGE_BYTES);
    __bootstrap_flash_tuning_reference_start = ABSOLUTE(.);
    *(.flash_tuning.reference);
    __bootstrap_flash_tuning_reference_end = ABSOLUTE(.);

  } > FLASH_XIP
}

ASSERT((__bootstrap_flash_tuning_reference_start % FLASH_TUNING_PAGE_BYTES) == 0 &&
       (__bootstrap_flash_tuning_reference_end - __bootstrap_flash_tuning_reference_start) >=
           FLASH_TUNING_REFERENCE_BYTES,
       "Flash tuning reference must span the layout's aligned reference bytes");
