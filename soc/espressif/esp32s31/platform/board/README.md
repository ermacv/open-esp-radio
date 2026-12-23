# ESP32-S31-Function-CoreBoard-1

`oer-soc-espressif-esp32s31-platform-board` supplies the board's conducted-power
limits; the antenna's gain in them is its module's fact.

The crate links no runtime or radio role. The
[bootstrap](../../../family/platform/bootstrap/README.md) owns cold boot;
the [runtime](../../../family/platform/runtime/README.md) owns stage-two
adoption, interrupts and retained fault reporting. Board/module facts live
in [platform](../../facts/README.md); reset recovery belongs to
[host tooling](../../../../../docs/hardware-errata.md).
