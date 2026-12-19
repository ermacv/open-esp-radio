# ESP32-S31 layout

`oer-chips-esp32s31-platform-layout` is the staged-boot address map of the board. Its
build generates `LAYOUT` from the [chip facts](../../facts/README.md) and the
chip's stack policy, for the bootstrap and the board. The links of its
images read the same facts through the committed scripts in
[`linker`](linker): `runtime.x`, `bootstrap.x` and the module's
`modules/<module>/module.x`, which `cargo registers generate` renders
([`oer-tools-chip-render`](../../../../tools/chip/render/README.md)'s
`script`); they are never edited.

The chip-neutral contract is
[`oer-chips-family-platform-layout`](../../../family/platform/layout/README.md).
