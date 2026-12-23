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

A folder is what its code knows: a package lies with the most specific thing it
knows, and what knows less is used by what knows more, never the reverse
([where things go](docs/repository-layout.md)).

| Path | It knows |
| --- | --- |
| **On the chip** | |
| `portable/` | nothing outside: how a value is said, memory lent, a processor spoken to ([groups](docs/repository-layout.md#the-groups-of-portable)) |
| `ip/` | one piece of hardware, whatever carries it: a SoC's block or a part beside it, with its facts, code and model |
| `protocols/` | a standard or an agreement of two sides, sans-IO: Wi-Fi, what the radios share, network, HIL |
| `soc/` | a chip: `<vendor>/<soc>/` its register model, PAC, HAL, PHY, drivers, bootstrap and application entry; `<vendor>/family/` what every chip of the vendor's family shares (staged boot, executor, facts) |
| `oer/` | what an application may ask: the application entry (`oer`), the chip selected by the build |
| `examples/` | one application each |
| **On the developer's computer** | |
| `os/` | this computer's system: files, programs, a serial port, waits, a command line ([os](os/README.md)) |
| `analysis/` | binaries, bound to no vendor and no chip ([Blobray](analysis/blobray-README.md)) |
| `build/` | how an image is made of facts and code ([build](build/README.md)) |
| `board/` | one board plugged into this computer ([board](board/README.md)) |
| `lab/` | a laboratory's boards, their leases and equipment; nobody else needs it ([lab](lab/README.md)) |
| `tools/` | several of these at once: `cargo fw`, the comparison with the vendor, the layer tests ([tools](tools/README.md)) |
| **On both** | |
| `hil/` | what is checked on hardware: images on the entry, probes below it, their services, agent and host programs, `cargo hil` ([hil](hil/README.md)) |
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
