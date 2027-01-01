# oer-tools-vendor-cli

`cargo vendor-check`: the vendor checks on a chip's pinned artifacts. Its
commands are `diff`, `copies`, `lineage`, `provenance`, `check provenance`,
`check interrupts`, `check peripherals` and `phy-archive` ([PHY archive audit](PHY_ARCHIVE.md)). The pins come from
[`oer-build-pins-artifacts`](../../../build/pins/artifacts/README.md).

## Interrupt sources

`cargo vendor-check check interrupts --chip <chip>` compares the number and the name of every
interrupt source in the chip's rows, bound or not
(`soc/<vendor>/<soc>/registers/chip.toml`), with the enumeration of the pinned
`soc/interrupts.h`. It names each source that differs or that one side alone has. Two rows with
their numbers exchanged load and build, and nothing else sees them.

## Peripherals

`cargo vendor-check check peripherals --chip <chip>` compares the tree of the chip's peripherals
([format](../../../build/registers/model/README.md#the-tree-of-the-peripherals)) with the pinned lists: every base of
`soc/reg_base.h`, every number of `hal/gdma_channel.h` and every bit of `soc/pmu_icg_mapping.h` has its row, and no row
that cites them has another. Whom a number belongs to is not compared, for the vendor's
names are not ours.

## Copies

`cargo vendor-check copies --chip <chip>` writes
`target/verification/<chip>/copies.json`. Its `analysis_resources` lists the
`copies` resources and input identities of each MMIO comparison or
gap inventory; repeated ROM comparisons stay separate. The default is
1,000,000,000,000 work units, and `--max-work-units` overrides it. The
process's heap has a 4 GiB limit, at which Rust prints `memory allocation of
N bytes failed` and aborts. The typed counts come from each `mmio_diff` result. A comparison that
exhausts its budget fails the run, and no report is written.

A function's ROM copy is found in a comparison by its symbol name, the way
`mmio-diff` reports each function by its place. Where a side holds several
copies of the name, or the comparison pairs a copy with a function of
another name, with none, or leaves it ambiguous, the verdict is
`several-copies`. The accesses shown are then those of every comparison of
a copy of the name (a pair of two names counts for both), and every access
of a copy compared with none that no such copy of the other side makes as
well. With one copy on each side, a copy the analysis blocks or skips makes
the verdict `unknown`, however the comparison pairs the other.

## Names carried from an older archive

`lineage` carries source function names from an early archive of a vendor to a
later one whose functions carry generated names
([how it pairs them](../../../analysis/lineage/README.md)):

```console
cargo vendor-check lineage \
  --repo ../esp32s31-bt-lib --library libbtdm_common.a \
  --obfuscated-prefix r_sym_ \
  --source https://github.com/espressif/esp32s31-bt-lib \
  --out target/symbol-lineage/libbtdm_common.json \
  --names target/symbol-lineage/libbtdm_common.toml \
  --redefine-syms target/symbol-lineage/libbtdm_common.syms
```

The pinned Controller archives of `esp32s31-bt-lib` carry generated names. The
source names are in its first archive commit, `31c3094`, so the chain of every
later revision is needed, and the pin, the last of them, is not enough: clone the
[vendor's repository](https://github.com/espressif/esp32s31-bt-lib), check out
the pinned revision (`soc/espressif/esp32s31/vendor/artifacts.toml`) and run, for
`libble_app.a` and for `libbtdm_common.a` (`libbredr_app.a` has source names
in every commit):

```console
cargo vendor-check lineage --repo <clone> --library libble_app.a \
  --obfuscated-prefix r_sym_ --obfuscated-prefix sym_ \
  --obfuscated-prefix brk_sym_ \
  --source https://github.com/espressif/esp32s31-bt-lib \
  --out target/symbol-lineage/libble_app.json \
  --names target/symbol-lineage/libble_app.toml
```

It takes some twenty seconds a library. Later archives add the `sym_` and
`brk_sym_` schemes to `r_sym_`. A name does not describe current behaviour:
a statement about a function still comes from its current body. The name of a
function without an entry is found by hand, and the reference that uses it
says how.
