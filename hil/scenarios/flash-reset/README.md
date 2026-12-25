# flash-reset

The host program over the probe
[`esp32s31-flash-reset`](../../probes/esp32s31-flash-reset/README.md):
what the flash controller's reset clears, and the flash
driver's take after it. The case `flash-reset`, in this order:

1. the words, both controllers' whole records, the flash MMU's 1024 entries and the word at the start of
   the first valid entry's page, before the reset;
2. the pulse, which answers the words read inside its masked stretch and
   the stretch's cycles;
3. the words, the records and the MMU after it;
4. a word of the same page at `0x8000`, a line the read before did not bring into the
   cache: its load ends the boot, and the host follows the restart.

It passes if both hold:

- every recorded word, and every field of the words kept by their fields, reads the reset
  that the register model of the checkout tells, in the bits it tells. A word without a
  reset there is listed (`after.facts`, `untold`) and decides nothing;
- the boot ends with a load's access fault at the address read, told by the next boot
  (`faulted-at-the-load`, `HW_S31_FLASH_RESET_WORDS_20261221`). An answer
  (`answered-behind-the-reset`), a stall and any other end fail.

Every answer waits at most 5 s. One that does not come ends the case
with the verdict naming its step (`stalled-after-the-reset`,
`stalled-reading-the-flash`, …), and a board that started again elsewhere, or by another
end, with `restarted-…`. The words before the reset and the MMU are measurements.

The case `take-after-reset`, in this order:

1. the flash MMU's entries, and of them the first two that map one flash
   page;
2. the word at `0x8000` of that page, read through the later entry;
3. the pulse;
4. the take, which answers what the driver's take found (the controllers'
   words, the keeper's flash clock) and what the same take found after it;
5. the same word, read through the earlier entry: another address of the
   window, so a line the cache was not given, and one whose offset tells
   the set-up's 64-KiB page from the reset's 256-KiB one;
6. the board's reset.

Its verdict is `read` when the word after the take is the word before the
reset, and `read-another-word` when it is not; a missing answer is named
by its step as above (`stalled-in-the-take`,
`restarted-reading-the-flash-after-the-take`, …). What the takes found is
a measurement, not a verdict.

The case `load-with-the-bus-shut` (Q3) asks one shut read twice in one
session, `read-back` and `read-back-and-settle` by what follows the
instruction bus's opening, each of a flash page of its own. A request that
does not come back does not end the case: the host follows the restart, or
resets the board, and asks the record. Each request has two verdicts:

- `verdict.loads`, by the record alone: `equal` if the bus read back shut,
  the 64 words are the command port's by the host's comparison and by the
  device's, and the controls hold (the open loads and the lines kept read
  the first page, no line of the two pages is alike, no line of the second
  is blank);
- `verdict.opening`, by the return: `returned`, `faulted-at-the-return`,
  `stalled-at-the-return`, or the name of an end elsewhere.

The case passes if both requests are `equal` and `returned`.
