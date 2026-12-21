# flash-reset

The host program over the probe
[`esp32s31-flash-reset`](../../probes/esp32s31-flash-reset/README.md):
what the flash controller's reset clears (tasks/711, Q-C3), and the flash
driver's take after it (B2). The case `flash-reset`, in this order:

1. the words, both controllers' whole records, the flash MMU's 1024 entries and the word at the start of
   the first valid entry's page, before the reset;
2. the pulse, which answers the words read inside its masked stretch and
   the stretch's cycles;
3. the words, the records, the MMU and a word of the same page at `0x8000`, a line the
   read before did not bring into the cache, after it;
4. the board's reset.

Every answer waits at most 5 s. An answer that does not come ends the case
with the verdict naming its step (`stalled-after-the-reset`,
`stalled-reading-the-flash`, …), and a board that started again with
`restarted-…`; `answered` is the verdict when every answer came. The
measurements are the record: the case decides nothing of what the reset
clears.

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
