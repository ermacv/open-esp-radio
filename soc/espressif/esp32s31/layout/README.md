# ESP32-S31 layout

`oer-soc-espressif-esp32s31-layout` is the staged-boot address map of the board. Its
build generates `LAYOUT` from the [chip facts](../facts/README.md) and the
chip's stack policy, for the bootstrap and the board. The links of its
images read the same facts through their scripts, `runtime.x`, `bootstrap.x`
and the module's `module.x`, which each link renders
([`oer-build-chip-render`](../../../../build/chip/render/README.md)'s
`script`).

From the same facts it renders the windows of the flash's and the PSRAM's MMU with its page (`memory`), and the chip
selects, the voltages and the boot's read mode of the devices beside the SoC (`devices`): what the drivers of these
memories and the bootstrap read.

The chip-neutral contract is
[`oer-soc-espressif-family-contracts-layout`](../../family/contracts/layout/README.md).
