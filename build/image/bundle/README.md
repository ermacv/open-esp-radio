# Image bundle

`oer-build-image-bundle` is the format of what one image build makes: a directory
with a `bundle.json` manifest, the runtime ELF, the encoded flash contents and
the gate reports. The crate holds the format only. `oer-build-image-build` fills and
publishes a bundle, `oer-build-image-checks` examines the ELF files of one, and a
flash writer (`oer-board-device`) reads one; none of the readers needs the build
pipeline or its analysis layers.

An `ImageBundle` is one directory with a `bundle.json` and these files:

| File | Content |
| --- | --- |
| `runtime.elf` | The application ELF (the staged boot's stage-two runtime) |
| `application.bin` | The encoded ESP application image (the staged boot's bootstrap with the packed runtime embedded) |
| `bootloader.bin`, `partitions.bin` | The second-stage bootloader and the binary partition table |
| `otadata.bin` | The OTA selection of the first slot (staged only) |
| `runtime.bin`, `bootstrap.elf` | The packed runtime and the bootstrap (staged only) |
| `placement.txt`, `runtime-stack.txt`, `interrupt-stack.txt`, `bootstrap-stack.txt` | Gate reports |
| `bootstrap-placement.txt` | Mandatory cache-off bootstrap code/constant placement |
| `bootstrap-loader.txt` | Encoded mapped-segment count required by the chip's loader, when specified |
| `runtime-frames.txt`, `bootstrap-frames.txt` | Every recorded frame of at least 1 024 B or above the move limit, exceptions with ceilings and spare bytes, and what the check refuses |
| `interrupt-placement.txt` | Interrupt code placement, paths to cached functions, static data references and objects, and free SRAM |
| `role-path.json`, `runtime-path.txt` | Of an image that asks for its role's path: what its runner told, and what the image has of it |
| `path-in-sram.x`, `path-in-order.x` | The functions of that path as the final link takes them; empty without one |
| `image-linker.toml`, `link.x`, `strict-placement.toml` | Runtime linker analysis inputs, the final link's part of the runtime's link (its stacks and the strict code and data it selects) and the functions and data moved with their input sections |
| `large-values.json`, `large-values.txt` | Compiler values above the move limit and workspace coverage |
| `taken.json` | The image's taken-address fact: every unit's coverage, the bodies read and their direct calls, the callees without a body, targets, indirect calls, retypings and refusals, and the bodiless functions read in the toolchain's archives |
| `report.json` | The image's record: provenance, each ELF's memory, each requested check's verdict (a check's result is `CheckResult`, of an ELF `CheckedElf`) and the warnings ([image record](../report/README.md)) |
| `texts.json` | What the numbers of texts stand for that the program and its bootstrap say (staged only; [below](#the-texts)) |
| `build.log` | Every step's standard error |

The manifest records `purpose: Flash` or `Analysis`, the
chip, the boot kind, the offset of each flash file it places (`flash`: a
`Content` to its offset, the bootloader, the partition table and the
application always, the OTA selection where the chip selects slots by OTA
data), resolved from the ROM, the second stage and the partition table when
the bundle is built, so a reader needs none of them, how a written image
starts (`start`, the ROM's), the reports by file name and what
the application was built from (`build`): a package of the workspace with its
choice (`Build::Package(BuildChoice)`: the features asked for, whether the
defaults were on, the instrumentation classes they compiled), or an ESP-IDF
catalog project (`Build::EspIdf`), which has no such choice. A constructor
takes it. A manifest that does not parse, for a key it lacks or one more, says to
build the bundle again; a missing purpose never defaults to `Flash`, and a
missing build is never read as an empty choice. The LAB service of another tree
reads it too, so a change of its form raises the LAB protocol's number.

## The texts

A program says a text by its number ([a line](../../../protocols/host-link/line/README.md)), and
`texts.json` (`texts::Texts`) has the texts: a table for the bootstrap and one for the program, each
under its name, the CRC-32C of its section, which the running image says too. By another image's
table no line is shown. **Whoever ships an image keeps its `texts.json`: without it its log is
numbers for ever.** The texts themselves are in no image, nor are the names of their source
files; a panic's are, which the compiler puts there.

## Reading

`ImageBundle::load` verifies every flash file against the digest the manifest
recorded, for either purpose. `ImageBundle::snapshot` reads the flash files
once into owned bytes, verified the same way: what a write hashes into its
receipt and writes over USB. The shared snapshot reader refuses
`Analysis` before supplying bytes to any writer, including `cargo fw` and HIL.
`ImageBundle::segments` is what a flash writes: bootloader, partition table and
application at the recorded offsets, the OTA selection last. Board support
writes these files and encodes nothing.

## Publication

A bundle is written plainly in its output directory. A builder empties the
directory and writes the bundle's files there, and `ImageBundle::publish`
records each flash file's SHA-256 and length in `bundle.json`, the bundle's
last file. A build that fails or is cut short leaves an incomplete bundle:
without `bundle.json` it does not load, and a flash file rewritten under an
older manifest fails its digest. The next build of the output empties it and
writes it again.

Run host regressions with `cargo test -p oer-build-image-bundle`.
