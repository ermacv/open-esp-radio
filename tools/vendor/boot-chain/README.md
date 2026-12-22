# oer-tools-vendor-boot-chain

The vendor SDK's boot chain after the ROM, as host data: the second-stage
bootloader and the partition table. Each is its own owner, read from its
own file, and no type of this crate joins them, nor joins either with the
ROM. The ROM as the first-stage loader is a chip fact (`[rom.boot]` of the
chip's ROM layer, [`oer-tools-chip-facts`](../../chip/facts/README.md)).

| Module | File | What it states |
| --- | --- | --- |
| `second_stage` | `soc/<vendor>/<soc>/vendor/esp-idf/second-stage.toml` | the ESP-IDF revision the loader is built from, where the loader comes from (`espflash`'s bundled build, or the image's own ESP-IDF build), the offset it reads the partition table at, the application header it switches the flash to, and for a chip whose images it loads into the chip's memory (`[memory]`) its mapped segments, the end of the application's SRAM, where it runs while it loads and the retained memory it reserves |
| `partitions` | `soc/<vendor>/<soc>/vendor/esp-idf/partitions/applications.csv` | the one partition table: one application partition, one OTA data partition; its binary form and the OTA data that selects a slot |

Every value of `second-stage.toml` carries its `SOURCE:` at the file's one
revision, the revision of the pinned loader; a value that cannot be read
there says so at its line.

Two values are functions of the chip's memory and the second stage,
computed here and nowhere else: `second_stage::bootstrap_sram` (the internal
SRAM the bootstrap links in, below the loader's application SRAM end and
clear of every range the ROM keeps until stage two starts) and
`second_stage::boot_stage_word` (the last retained word below the loader's
reserve).

The image pipeline (`oer-tools-image-build`) reads the three owners apart
and records in an image bundle where each file goes; the bundle's reader
needs none of them. The chip render (`oer-tools-chip-render`) takes the
second stage for the bootstrap's SRAM and the boot's stage word; the LAB
service takes it for the boot's stage word.

The CSV reader takes explicit offsets and sizes, decimal and hex numbers
and K/M size suffixes, the named subtypes `factory`, `ota_0` through
`ota_15`, `nvs`, `ota` and `phy`, numeric byte subtypes and the flags
`encrypted` and `readonly`, and refuses a table past the module's flash.
Binary entries use bounded `oer-portable-wire` cursors and typed fields.
The writer emits an MD5 record and erased padding; the reader accepts the
format's optional MD5, verifies any MD5 present, and requires an erased end
marker. Unknown flag bits and all label bytes survive a binary round trip.
Invalid input returns typed errors, including unknown types, overflow,
overlaps and malformed records. The format facts (records, MD5 record, OTA
data) are an independent implementation, not an ESP-IDF port; each carries
its `SOURCE:`. `tracked` holds the committed files of the chips with a profile
for tests and for tools that read no tree.
