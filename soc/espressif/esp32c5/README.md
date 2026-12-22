# ESP32-C5

The repository holds no Rust code for the ESP32-C5. The chip is a peer of the
stand: ESP-IDF applications run on it as reference peers for the ESP32-S31.

| Path | Holds | Read by |
| --- | --- | --- |
| `vendor/artifacts.toml` | the pin of the ESP-IDF revision and vendor archives the peers build against | `oer-tools-pins-artifacts` |
| `facts/peer.toml` | the chip of the peer board: its Rust target, its ROM as the first-stage loader (`[rom.boot]`: where it reads the first image, in which mode, how a written image starts) and its module's flash | `oer-tools-image-build` (the bundle of a catalog image) |
| `vendor/esp-idf/second-stage.toml` | the ESP-IDF second-stage bootloader the peers build: the partition table's offset and the application header | `oer-tools-vendor-boot-chain` |
| `vendor/esp-idf/partitions/applications.csv` | the peers' partition table, whose one application partition is where the application lies | `oer-tools-vendor-boot-chain` |

The peers are in [`tools/lab/peers`](../../../tools/lab/peers) and
[`tools/vendor/references/esp32c5`](../../../tools/vendor/references/esp32c5); the board's
reset behavior is in [hardware errata](../../../docs/hardware-errata.md).
