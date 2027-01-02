# Source policy

What may enter the repository, and how production code records the hardware
knowledge it uses.

Included:

- the radio libraries: protocols, PAC, blocks, PHY and drivers;
- reviewed hardware descriptions (`soc/<vendor>/<soc>/registers/`) and the PAC generated from them;
- recovered hardware tables and calibration coefficients, including values
  recovered from vendor binaries, represented in production source;
- recovered facts as data, beside what they tell of (`soc/<vendor>/<soc>/registers/evidence/`,
  `vendor/`, a unit's `facts/`);
- architecture, API contracts, operating instructions and capability limits.

Excluded:

- vendor ELF files and static archives;
- disassembly dumps and unreviewed extraction artifacts;
- generated proprietary headers;
- radio ROM or vendor ABI bindings, `esp-wifi-sys` and hidden runtime dependencies;
- credentials.

Production builds link no vendor radio binary and no radio ROM ABI.

Platform ROM functions called by our code are chip facts: each entry point
has its address and a `SOURCE:` citation of a pinned ESP-IDF ROM linker
script or ROM ELF. The ROM linker script is generated from those facts and
exports only the declared entry points. libc and compiler intrinsics come
from `compiler_builtins`, not ROM.

## Recovered tables and coefficients

Required hardware data belongs in the implementation that consumes it. Its
origin in a binary is not a reason to exclude it, replace it with an older
table, approximate it, or defer an otherwise supported implementation.

A recovered value carries its source. Beside the definition, a `SOURCE:` block
names the pinned artifact (library and member, or ROM), the symbol, and the
chips whose pinned artifacts the facts describe, in parentheses after the
marker: `SOURCE(esp32s31):`. A block under a chip's own directory may omit the
list. The pinned artifacts are listed in
`soc/<vendor>/<soc>/vendor/artifacts.toml` (`esp32s31`, `esp32c5`); reviewed
function fingerprints are in `soc/<vendor>/<soc>/vendor/facts/provenance.toml`, and
the names of functions the vendor renamed are recovered by
`cargo vendor-check lineage` ([lineage](../analysis/lineage/README.md)).
State unknown
physical units explicitly. Retain exact numerical behaviour; do not assert
equivalence by comparing a table with a duplicate fixture.

A function that several pinned artifacts define (the ROM's copy and a
library's) is cited by the copy its facts were read from
(`libpp[pm.o]::pm_parse_beacon`, `rom[]::pm_tbtt_process`).

Raw archive or ELF files, section dumps, disassembly and unreviewed extraction
outputs stay outside the repository. A reviewed table expressed as named
source constants is hardware knowledge, not an excluded dump.

Audit reports, work plans, experiment diaries and migration histories are not
tracked documentation. Run outputs belong under ignored output directories.

References to vendor or ROM symbol names in comments describe provenance and
behaviour only; they are not link dependencies.

## One licence

The repository has one licence, the root's, and every package takes it
(`license.workspace = true`). No package, file, citation or record names
another, and nothing checks one.

**The works of others may be read, whatever their licence; what enters the
repository is facts**: values, layouts, addresses, the order of operations,
names, behaviour, and the tables and coefficients that the hardware needs, each
with its `SOURCE:`. No code enters, neither copied nor translated line by line
into another form. A rule of a protocol is checked against its standard and
cites it. Where a table is a work's own and no fact of the hardware, a
measurement on the stand takes its place; where that is not possible, it goes
to the owner as a question and is never kept silently.

**The programs of others are used as they are**: a vendor's library or ROM,
BusyBox, hostapd and the host's tools are built, analysed, run in emulation or
linked into a comparison image, locally or in CI. None of them, modified or
not, is published by us or presented as ours.

The root's [`NOTICE`](../NOTICE) names the few works that the repository holds
something of, with the text each asks for. A new one gets its entry there in
the change that brings it, and nowhere else.
