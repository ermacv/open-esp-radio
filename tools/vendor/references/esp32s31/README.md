# ESP32-S31 vendor firmware

ESP-IDF applications that run vendor code on the HIL board, so hardware
cross-checks compare vendor and production behavior on the same device.
Each project is an entry of the stand's firmware catalog (its
`firmware.toml`): `cargo fw idf build <image>` builds it against the
pinned ESP-IDF and the pinned vendor archives of
[`artifacts.toml`](../../../../soc/espressif/esp32s31/vendor/artifacts.toml), with outputs and `build.json` in
`target/vendor-firmware/esp32s31/<project>/`, and `cargo fw flash
<image> --board <id|MAC>` builds it where its build is not current, writes it with its
own bootloader and partition table, starts it and journals it. Each application uses the HIL
partition table, so the HIL runner flashes it into `ota_0` like a production
image.

| Project | Behavior |
| --- | --- |
| `ble-scan-reference` | Catalog image `ble-scan-vendor-reference`. The pinned BLE Controller over VHCI answers `SCAN <ms> [ACTIVE]` (at most 10000 ms) with a passive or active legacy scan at the open scanner's HIL parameters and prints `@SCAN` counts, then four snapshots of the completed scanner item, link state, scan state machine, SCAN_REQ descriptor and buffer, and one BLE MAC register image (`@ITEM`, `@LINK`, `@STATE`, `@TXD`, `@TXB`, `@CTX`, `@REG`). A linker wrap of the scanner's item-end memory-manager call takes the snapshots. `SCANF <ms> <aa:bb:cc:dd:ee:ff> [ACTIVE]` scans with filter policy 1 and that one public address in the filter accept list and also counts reports from other addresses. `FAL` prints the Controller SRAM blocks and BLE MAC words each list command changes (`@FALBLK`, `@FALREG`) and the list size (`@FALSIZE`); `FALST` prints the status and published entry count of each list precondition: absent removal, duplicate addition, capacity and address type (`@FALST`). `SYNC` resets the Controller. |
| `ieee802154-reference` | ESP-IDF's IEEE 802.15.4 driver on the ESP32-S31 behind its [line protocol](ieee802154-reference/README.md), for on-air comparison with the open driver and for the IEEE 802.15.4 points of the calibration cross-check. Its catalog image is `ieee802154-vendor-reference`. |
| `phy-tracking-reference` | Catalog image `phy-tracking-reference`. A Wi-Fi station that initializes the network interface and starts Wi-Fi, so its image, its bootloader and the ESP-IDF component archives of the build hold the PHY, Wi-Fi, network-stack and logging code; the pins name them by id and Blobray reads them. |
| `wifi-injector-reference` | Catalog image `wifi-injector-vendor-reference`. The [Wi-Fi frame source peer](../../../../lab/peers/esp32c5-wifi-injector/README.md)'s application built for the ESP32-S31: the vendor Wi-Fi driver sends unicast non-QoS data frames at one fixed PHY rate behind the peer's line protocol and reports whether each was acknowledged, a vendor transmitter for receive tests of the open station on another board. |
