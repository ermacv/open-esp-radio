# ESP32-S31

The chip implementation, from its facts up to the application entry, on the
[family's skeleton](../family/README.md). A crate's layer is its role in
`oer-tools-test-layers`, not its directory.

| Layer | Directory | Holds |
| --- | --- | --- |
| Facts | [`registers/`](registers/README.md), [`facts/`](facts/README.md), `vendor/`, [`knowledge/`](knowledge/README.md) | The register model, chip, module and board facts, vendor pins, hardware-free chip knowledge |
| PAC | [`pac/`](pac/README.md) | Sourced hardware geometry, typed access and one root claim |
| HAL | [`hal/`](hal/README.md) | Owners and hardware atoms: `system`, `power`, `peripherals`, `radio` |
| Platform | [`platform/layout/`](platform/layout/README.md), [`platform/board/`](platform/board/README.md), [`platform/bootstrap/`](platform/bootstrap/README.md) | The address map, the board's settings, cold boot |
| Drivers | [`drivers/aes/`](drivers/aes/README.md), [`drivers/radio/phy/`](drivers/radio/phy/README.md) | Typical AES; calibration, tracking, retained state and RF lifecycle |
| Port | [`drivers/radio/ieee80211/port/`](drivers/radio/ieee80211/port/README.md) | The receive port over the HAL: the ring's keeper, the MAC bank's handler |
| Session | [`drivers/radio/session/`](drivers/radio/session/README.md) | The radio's session: the PHY's registration, Wi-Fi's level and the port's questions as one task's life |
| Composition | [`platform/runtime/`](platform/runtime/README.md) | The image's chip platform and retained faults |
| Application entry | [`entry/`](entry/README.md) | Boot, interrupt layout, executors and service tasks behind `oer` |

`hal/src/radio/` holds the radio's atoms; `drivers/radio/` holds the crates
above them. [Coexistence](../family/radio/coex/README.md) policy is the family's.

Exclusive root ownership and inactive route selection do not establish safe
active protocol switching. PHY maintenance admission, protocol power-save
policy and physical RF/clock shutdown have separate owners. Standalone
protocol paths do not establish joint-radio arbitration or RF qualification.
