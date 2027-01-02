# open-esp-radio

Source-only `no_std` radio stack in Rust for Espressif chips, today Wi-Fi on
the ESP32-S31, without the vendor's radio binaries. The stand's ESP-IDF peers run on the ESP32-C5.

**Status.** The tree contains portable protocol cores and runtimes, host
reference models and tests, the S31 register model, PAC, blocks, PHY and drivers
for Wi-Fi. Of Bluetooth LE and IEEE 802.15.4 it holds the register model's
facts. Application images, HIL scenarios
and ESP-IDF peers exercise those components; their implemented scope is
documented beside the code. The [architecture](docs/architecture.md) describes
the system and its boundaries.

Not affiliated with or endorsed by Espressif Systems.

## A first program on a board

You need a board with an ESP32-S31, plugged in by its USB Serial/JTAG connector, and a Linux
computer with `git`, a C compiler (`cc`) and [rustup](https://rustup.rs). Nothing else is
installed and nothing is configured: rustup fetches the pinned toolchain by itself.

```console
git clone https://github.com/ermacv/open-esp-radio
cd open-esp-radio
cargo fw run log
```

`cargo fw run` builds the program [`examples/log`](examples/log/src/start.rs), writes it over what the
board held, starts it and shows what it says. The console ends with

```
    2.048029 work     info  running for 2 s
    3.048037 work     info  running for 3 s
    3.048040 work     info  OER-RESULT: pass it runs
```

The program runs on. `cargo fw monitor log` shows it again, until Ctrl-C.

**The first time takes some four minutes and 3.5 GB**: 40 s for the toolchain and 160 s for the
command, measured in a fresh clone with nothing fetched, six jobs on a desktop computer. The second time is 12 s.

**If the port may not be opened**, your user is not in the group that owns it: `uucp` on Arch Linux, `dialout` on
Debian, Ubuntu and Fedora. The refusal names the group. Add yourself, then log in again:

```console
sudo usermod -aG dialout $USER
```

**If several boards are plugged in**, the command lists them; name one with `--board` and its MAC or port, or take
the first that is free with `--board any`.

Further: [the commands](tools/fw/README.md), [the examples](examples/README.md), [what a program of your own may
name](oer/README.md), [checks with a verdict](hil/README.md) such as `cargo hil run aes`.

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
| `soc/` | a chip: `<vendor>/<soc>/` its register model, PAC, root, PHY, drivers, bootstrap and what an image starts with; `<vendor>/family/` what every chip of the vendor's family shares (staged boot, executor, facts) |
| `oer/` | what an application may name (`oer`), its chip selected by the build |
| `examples/` | one application each |
| **On the developer's computer** | |
| `host-os/` | this computer's system: files, programs, a serial port, waits, a command line ([host-os](host-os/README.md)) |
| `analysis/` | binaries, bound to no vendor and no chip ([Blobray](analysis/blobray-README.md)) |
| `build/` | how an image is made of facts and code ([build](build/README.md)) |
| `board/` | one board plugged into this computer ([board](board/README.md)) |
| `lab/` | a laboratory's boards, their leases and equipment; nobody else needs it ([lab](lab/README.md)) |
| `tools/` | several of these at once: `cargo fw`, the comparison with the vendor, the layer tests ([tools](tools/README.md)) |
| **On both** | |
| `hil/` | what is checked on hardware: images on `oer`, probes on the composition itself, their services, agent and host programs, `cargo hil` ([hil](hil/README.md)) |
| `docs/` | architecture, source policy, hardware errata and topic pages |

## Build

The toolchain is pinned in `rust-toolchain.toml`.

```console
cargo test
cargo lint
cargo check -p oer-soc-espressif-esp32s31-root --target riscv32imafc-unknown-none-elf
```

The S31 workspace uses its own PAC, root, reset entry and staged runtime.
Host `espflash` encodes and flashes images; no esp-* platform crate is linked.

## License

MIT OR Apache-2.0, the whole repository. [NOTICE](NOTICE) names the works of others that it
holds something of.
