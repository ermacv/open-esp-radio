# ESP32-S31 layout

`oer-chips-esp32s31-platform-layout` is the staged-boot address map of the board. Its
build generates `LAYOUT` from the [chip facts](../../facts/README.md) and the
chip's stack policy, for the bootstrap and the board. The links of its
images read the same layout from the facts
([`oer-tools-chip-render`](../../../../tools/chip/render/README.md)'s `link`),
with this chip's ROM script and `linker/dma-window.x`, which the register
model generates.

The chip-neutral contract is
[`oer-chips-family-platform-layout`](../../../family/platform/layout/README.md).
