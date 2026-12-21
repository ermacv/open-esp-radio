# flash-reset

The host program over the probe
[`esp32s31-flash-reset`](../../probes/esp32s31-flash-reset/README.md):
what the flash controller's reset clears (tasks/711, Q-C3). One case,
`flash-reset`, in this order:

1. the words, the flash MMU's 1024 entries and the word at the start of
   the first valid entry's page, before the reset;
2. the pulse, which answers the words read inside its masked stretch and
   the stretch's cycles;
3. the words, the MMU and a word of the same page at `0x8000`, a line the
   read before did not bring into the cache, after it;
4. the board's reset.

Every answer waits at most 5 s. An answer that does not come ends the case
with the verdict naming its step (`stalled-after-the-reset`,
`stalled-reading-the-flash`, …), and a board that started again with
`restarted-…`; `answered` is the verdict when every answer came. The
measurements are the record: the case decides nothing of what the reset
clears.
