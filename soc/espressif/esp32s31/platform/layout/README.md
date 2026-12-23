# ESP32-S31 layout

`oer-soc-espressif-esp32s31-platform-layout` is the staged-boot address map of the board. Its
build generates `LAYOUT` from the [chip facts](../../facts/README.md) and the
chip's stack policy, for the bootstrap and the board. The links of its
images read the same facts through their scripts, `runtime.x`, `bootstrap.x`
and the module's `module.x`, which each link renders
([`oer-build-chip-render`](../../../../../build/chip/render/README.md)'s
`script`).

The chip-neutral contract is
[`oer-soc-espressif-family-contracts-layout`](../../../family/contracts/layout/README.md).
