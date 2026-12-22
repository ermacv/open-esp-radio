# open-esp-radio

Source-only `no_std` radio stack in Rust for Espressif chips, today Wi-Fi on
the ESP32-S31, without the vendor's radio binaries. The stand's ESP-IDF peers run on the ESP32-C5.

**Status.** The tree contains portable protocol cores and runtimes, host
reference models and tests, the S31 register model, PAC, HAL, PHY and drivers
for Wi-Fi. Of Bluetooth LE and IEEE 802.15.4 it holds the register model's
facts. Application images, HIL scenarios
and ESP-IDF peers exercise those components; their implemented scope is
documented beside the code. The [architecture](docs/architecture.md) describes
the system and its boundaries.

Not affiliated with or endorsed by Espressif Systems.

## Layout

| Path | Contents |
| --- | --- |
| `build/` | how an image comes of facts and code: the chips' facts, the register model, the link, the image's pipeline and checks ([build](build/README.md)) |
| `analysis/` | the analyzer of binaries, bound to no vendor and no chip ([Blobray](analysis/blobray-README.md)) |
| `board/` | what the host does with one board plugged into it ([board](board/README.md)) |
| `lab/` | a laboratory's boards, their leases and equipment; nobody else needs it ([lab](lab/README.md)) |
| `tools/` | the programs over these and the checks: `cargo fw`, the comparison with the vendor, the layer tests ([tools](tools/README.md)) |
| `portable/` | `no_std` libraries bound to no hardware: values, ports, records, crypto, memory, the machine ([groups](docs/repository-layout.md#the-groups-of-portable)) |
| `protocols/` | sans-IO protocols: Wi-Fi, the radio port, network, HIL ([layout](docs/repository-layout.md)) |
| `ip/` | the pieces of hardware that name no chip: a SoC's blocks and the parts beside it, each with its facts, code and model ([layout](docs/repository-layout.md)) |
| `soc/` | the hardware layers: `<vendor>/family/` what every chip of the vendor's family shares (staged boot, executor, facts), `<vendor>/<soc>/` one chip's register model, PAC, HAL, PHY, drivers, bootstrap and application entry |
| `oer/` | the application entry (`oer`): what an image uses, the chip selected by the build |
| `examples/` | examples on the entry |
| `hil/` | checks on hardware: images on the entry, probes below it, their services, agent and host programs, `cargo hil` ([hil](hil/README.md)) |
| `docs/` | architecture, source policy, hardware errata and topic pages |

## Build

The toolchain is pinned in `rust-toolchain.toml`.

```console
cargo test
cargo clippy --all-targets
cargo check -p oer-soc-espressif-esp32s31-hal --target riscv32imafc-unknown-none-elf
```

The S31 workspace uses its own PAC, HAL, reset entry and staged runtime.
Host `espflash` encodes and flashes images; no esp-* platform crate is linked.

## License

MIT OR Apache-2.0, except the crates holding ESP-IDF ports, which are
Apache-2.0 only; packages depending on one declare Apache-2.0 as their
effective license in Cargo metadata; see [NOTICE](NOTICE) for attribution and third-party material.
