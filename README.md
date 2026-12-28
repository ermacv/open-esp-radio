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

## A first program on a board

You need a board with an ESP32-S31, plugged in by its USB Serial/JTAG connector, and a Linux
computer with `git`, a C compiler (`cc`) and [rustup](https://rustup.rs). Nothing else is
installed and nothing is configured: rustup fetches the pinned toolchain by itself.

```console
git clone https://github.com/ermacv/open-esp-radio
cd open-esp-radio
cargo fw boards
cargo fw build log
cargo fw flash log
cargo fw monitor log
```

`boards` lists what is plugged in. The first command builds the tool and the first `build` all that
lies below the program, some minutes each. `flash` writes the program over what the board held
and starts it. `monitor` shows what the program says, until Ctrl-C:

```
    5.048006 work     info  running for 5 s
    6.048014 work     info  running for 6 s
```

The program is [`examples/log`](examples/log/src/start.rs). It runs on without the computer;
`cargo fw reset` starts it again.

| If | Then |
| --- | --- |
| several boards are plugged in | name one: `--board` with its MAC or its port, from `cargo fw boards` |
| no board is listed | use the connector of the chip's own USB, and a cable that carries data |
| the port may not be opened | the message names the group that owns it and the command that adds you to it |
| the port is open in another program | the message names that program where you may see it |

A check with a verdict: `cargo hil run aes` writes a test of the AES accelerator and ends with
`4 pass, 0 fail, 0 incomplete`.
[`cargo fw`](tools/fw/README.md) has the rest of the commands, [`examples`](examples/README.md) the other programs, and
[`oer`](oer/README.md) is what a program of your own may name.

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
| `soc/` | a chip: `<vendor>/<soc>/` its register model, PAC, HAL, PHY, drivers, bootstrap and what an image starts with; `<vendor>/family/` what every chip of the vendor's family shares (staged boot, executor, facts) |
| `oer/` | what an application may name (`oer`), its chip selected by the build |
| `examples/` | one application each |
| **On the developer's computer** | |
| `os/` | this computer's system: files, programs, a serial port, waits, a command line ([os](os/README.md)) |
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
cargo check -p oer-soc-espressif-esp32s31-hal --target riscv32imafc-unknown-none-elf
```

The S31 workspace uses its own PAC, HAL, reset entry and staged runtime.
Host `espflash` encodes and flashes images; no esp-* platform crate is linked.

## License

MIT OR Apache-2.0, the whole repository. [NOTICE](NOTICE) names the works of others that it
holds something of.
