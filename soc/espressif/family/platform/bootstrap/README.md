# Espressif staged bootstrap

`oer-soc-espressif-family-platform-bootstrap` owns flash entry, the application descriptor,
payload validation, relocation and the non-returning stage-two handoff.
It reaches the chip through `oer-soc-espressif-family-contracts-platform`; the S31's platform
implements that contract. The mapping it leaves is the second stage's ground: that
stage holds no register of the PSRAM, of its cache or of its MMU.

The boot chain is ROM → ESP-IDF bootloader → flash bootstrap → stage two.
`cargo fw` encodes the pinned bootloader as DIO and the application as QIO,
using the chip's flash map. The bootstrap finds its payload through the flash
MMU, validates the stage-two header and CRC, copies PSRAM code and publishes
its caches before jumping. Peripheral owners do not cross that image boundary.

The entry (`entry.rs`) sets the stack, clears BSS and enables the FPU, then
programs the chip's PMA chain (`[pma-chain] ranges` of the chip facts, the
chain every hart's entry programs, rendered by this package's recipe from
the chip the port names), without a lock: the ROM's
entries leave PSRAM unwritable. Each word is written and not read back: what a CSR does not keep of a
bound, the build refuses. The flash's window is open up to the end of the image, a symbol of
this image's link that lies on a bound of the attributes: behind it lie the image's sum, its digest and
whatever the flash held. The runtime inherits the chain and at its entry closes the window, in which it has
nothing, by one write; nothing else takes the chain down.

The order of a cold start is the chip's bootstrap's, written in one place (the S31's
`soc/espressif/esp32s31/bootstrap/src/start.rs`, by its [README](../../../esp32s31/bootstrap/README.md)).
What is here is what that order says and stands on: its lines, the words that it leaves the next start and the
program, the staging of the runtime, its checks and the jump.

Where each hart stood when it was reset the mask ROM may keep: the
chip's start reads it, says it (`hart 0 stood at`) and hands it on with the start's number. The place is a
fact of the ROM (`[rom] stood`), and a chip whose ROM keeps none has neither its region in the
bootstrap's link nor the line. It names the image's harts alone.

**Every line is one record** (`line`), a line of the host link by the lane 0: its text lies in
the bootstrap's ELF, and its values are numbers and words of closed sets. A wait's name alone goes
as text, since it stands beside its bound. The chip's start makes the console (`line::Console`) of the early
writer, the boot's clock and the name of the texts, and lends it to every step that says
something. The first line names the texts (`Stage`), and so does the line that ends a start, in the
bootstrap's one way out (`BootLog::last`), and any behind a loss: all within the wait of the line
that they stand before. A start that ended says that line again each second (`LAST_LINE_EVERY`),
the name of its texts with it, until the watchdog resets the chip, which nobody feeds: who opens
the console later reads why. It leaves the next start the step that refused and the reason too
(`stage_word::refuse`), both as numbers of texts beside the name of their table, and that one says
them behind its first line: in words, or, where its own texts are another image's, by the numbers.
That line is lost where the console closed with the reset, so the program has the same in how the
last start ended (`last::end`).
A bootstrap that enters the program leaves the program the name of its texts
and the number of the next frame (`stage_word::said`), so that a start is one sequence.

The panic handler has no console and is silent, and so is a hart that may not boot: the next
start tells the stage. The writer waits for a reader once a record. Nobody may be reading, on a
charger or with no program at the port, and then each line waits its whole time. So the lines
of a start are a closed list (`Line::ALL`), and the chip's profile checks where it compiles
that all of them, each at the longest wait, and the bring-up itself fit the boot's budget.

All executable bootstrap code and ordinary constants stay in internal SRAM,
including out-of-line callees. Only explicit payload and tuning-reference
sections stay in flash. The linked-image audit enforces that placement;
the [staged layout](../../contracts/layout/README.md) defines the loader and
header contracts. Stage two adopts initialized memory without repeating cold
boot or changing its mapping.
