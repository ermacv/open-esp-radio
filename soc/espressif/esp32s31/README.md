# ESP32-S31

The chip implementation, from its facts up to what an image on `oer` starts with, on the
[family's skeleton](../family/README.md). A crate's directory is its layer.

| Layer | Directory | Holds |
| --- | --- | --- |
| Facts | [`registers/`](registers/README.md), [`facts/`](facts/README.md), `vendor/`, [`knowledge/`](knowledge/README.md) | The register model, chip, module and board facts, vendor pins, hardware-free chip knowledge |
| PAC | [`pac/`](pac/README.md) | Sourced hardware geometry, typed access and one root claim |
| HAL | [`hal/`](hal/README.md) | Owners and hardware atoms: `system`, `power`, `peripherals` |
| Platform | [`platform/layout/`](platform/layout/README.md), [`platform/board/`](platform/board/README.md) | The address map, the board's settings |
| First image | [`bootstrap/`](bootstrap/README.md) | Cold boot |
| Radio clocks | [`drivers/radio/clocks/`](drivers/radio/clocks/README.md) | The words by which the modem is clocked, the guards of its modules and what each shows |
| Drivers | [`drivers/radio/phy/`](drivers/radio/phy/README.md) | Calibration, tracking, retained state and RF lifecycle |
| Wi-Fi driver | [`drivers/radio/ieee80211/`](drivers/radio/ieee80211/README.md) | What fulfils the lower MAC's contract over the HAL: the ring's service, the MAC bank's handler |
| Session | [`drivers/radio/session/`](drivers/radio/session/README.md) | The radio's session: the PHY's registration, Wi-Fi's level and the port's questions as one task's life |
| Composition | [`composition/`](composition/README.md) | The image's chip platform and retained faults |
| Interrupt table | [`interrupt-table/`](interrupt-table/README.md) | The one table of the images on `oer`, the console's opening |

The HAL hands the radio's partitions out as they are; `drivers/radio/` holds the crates
that make their registers of them. [Coexistence](../family/radio/coex/README.md) policy is the family's.

Exclusive root ownership and inactive route selection do not establish safe
active protocol switching. PHY maintenance admission, protocol power-save
policy and physical RF/clock shutdown have separate owners. Standalone
protocol paths do not establish joint-radio arbitration or RF qualification.
