# Espressif staged-boot layout

`oer-soc-espressif-family-contracts-layout` is the chip-neutral contract of the staged
boot: the `Layout` type, in which each chip's layout crate
(`soc/<vendor>/<soc>/platform/layout`) generates its address map from the chip facts
(`oer-build-chip-facts`), the stage-two image header with the place of its checksum, the
input sections the boot zeroes. It is a `no_std` library without hardware
access, shared by the bootstrap, the stage-two runtime and the chip
layouts. The links read the same facts through each chip's rendered
scripts ([`oer-build-chip-render`](../../../../../build/chip/render/README.md)'s
`script`), whose sections are the family's link rows
(`[link]` of [`family.toml`](../../facts/layers/family.toml)).

`Region` keeps its geometry private. Its const constructor refuses an
exclusive end beyond `u32::MAX`; its const `first` and `after` operations
refuse subregions outside that geometry. These operations return `Option`,
Each derived region of `Layout` (the bootstrap's Flash text, the runtime's
PSRAM) is computed once by the facts' tool and rendered as a field; the
generated map admits each region in a const initializer and validates the
whole layout in a const item, which compares each derived field with what
its memory gives. The bootstrap rejects an invalid runtime PSRAM window
through its header failure path.

| Module | Owns |
| --- | --- |
| `memory` | `Region` and `Layout`: SRAM, Flash XIP, PSRAM and retained regions, the second-stage loader bound, the bootstrap PSRAM probe page, the MMU page, the image headers before the bootstrap's text, the handoff SRAM margin, the stage-two PSRAM window, stack sizes and hart count |
| `stage_two` | The little-endian image `Header`, its magic, ABI version (2) and size, the used-hart word (`harts_of`: one bit per hart with a task stack, which the bootstrap reads as a constant), and the place of the payload's CRC-32 (`CRC_OFFSET`), which `oer-portable-values-checksum`'s `RecordCrc32` computes with that field read as zero |
| `starts` | The count of the chip's starts, which the bootstrap raises and keeps with the stage it found, right below the boot's stage word, and the runtime reads; beside it the slow clock's rate, which each start measures and hands on, and where each hart stood when it was reset, as the mask ROM kept it |
| `handoff` | `SecondaryEntry`, the generated entry a secondary hart's launch writes to its boot word (minted only by the runtime; the boot hart is refused at monomorphization) |
| `zeroed` | The input sections the runtime's script places in regions the boot zeroes |
| `statics` | `zeroed_static!` and `retained_static!`: a static in a section that every boot zeroes or that a reset keeps, by a name of a closed set |
| `section!` | The input section names the code writes, rendered from the family's link rows by this crate's recipe (`build.rs`) into its build directory: an arm a name an output places, and none for a name no row places |

The bootstrap links all code and ordinary constants into internal SRAM,
including out-of-line callees and tables emitted by other crates. A section
attribute on an entry is not transitive across calls. Explicit payload and
tuning-reference input sections alone stay in flash. Every staged image build
audits the final bootstrap's executable and ordinary constant sections before
encoding it; this check also rejects a cached reused ELF during a diagnostic
run. The report is `bootstrap-placement.txt`. Every allocated flash section
must have an exact allowlisted metadata/payload name and non-writable,
non-executable flags; an ordinary or orphan constant is rejected regardless
of its name. The [image checks](../../../../../build/image/checks/README.md) own
that allowlist.

The S31 loader requires exactly two mapped ESP image records in its shared
D/I window (SOURCE in the second stage's `[memory] mapped-segments`,
`soc/<vendor>/<soc>/vendor/esp-idf/second-stage.toml`). The script
separates the real payload and tuning-reference spans across an MMU-page
boundary; neither contains executable bootstrap code. The staged encoder
checks the resulting image records after adjacent ELF sections merge and
emits `bootstrap-loader.txt`. This is a loader-format contract, not a
requirement for one code mapping and one data mapping.

Both staged links omit `.debug_aranges`: the pinned LLVM's fat-LTO emitter
can encode backward spans when CUs share an input section. Address lookup
uses the CU ranges and line tables retained in the ELF. Every entry script
ends with the engine's fixed debug part, which discards it; allocated
sections and their relocations are unaffected.

Every address, size and header constant of a script is a fact, written
with the fact and the file it comes from; nothing enters a link as a
`--defsym`.
Stage two's entry leaves the bootstrap's SRAM stack for its PSRAM task stack
before it copies or clears anything in SRAM. Stage two has
one placement: code and data in PSRAM; the task stacks in the region the chip's
`[memory] stacks` names (the S31's: PSRAM); interrupt entries,
per-hart interrupt stacks, hot code, critical state and DMA state in
internal SRAM. The shared panic handler and compiler panic entry helpers
also stay in SRAM, since an exception or interrupt may reach them with
caches unavailable. HAL owns the register-only reset preparation for each
chip; it must not reacquire locks held by the failing context.
Image panic hooks share this placement requirement, including their data.
The hook receives the platform's `PanicDetails`; an interrupt-context panic
omits text/location metadata that the compiler may have placed in PSRAM.
The final-image interrupt gate follows every linked compiler panic entry,
the platform handler and the image hook and rejects cached callees.
It also rejects static cached-memory references from the image hook and its
callees, including anonymous constants generated by the compiler.

## Layout seed

Code that runs from cached external memory is sensitive to where the linker
happens to place each function: an unrelated dependency change can re-sort
them and move a throughput figure by tens of percent. `--layout-seed <number>`
of `cargo fw build`, `cargo fw run` and `cargo hil run <scenario>`, a nonzero
decimal `u32`, makes the linker shuffle the ordinary `.text.*` and
`.rodata.*` input sections of the runtime with that seed. The image's
`bundle.json` and `report.json` and a scenario's results file name it. The build
hands it to the link in `OER_LAYOUT_SEED`; the variable set in the shell of
either command has no effect. The same seed reproduces the same image; only the binary is
relinked. The entry, trap and instruction-stream sections and the explicitly
placed ISR, hot and critical sections keep their placement. Zero is rejected,
because the linker would read it as a random seed that no build record could
reproduce.
