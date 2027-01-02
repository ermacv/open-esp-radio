# Build

How an image is made of facts and code. A product crate's recipe (`build.rs`)
names packages of this root alone; the rules are in the
[repository layout](../docs/repository-layout.md).

| Domain | Holds |
| --- | --- |
| `chip/` | the chip facts' model, its renders and links, the chips' profiles and stack policy, and `boot-chain/`: the vendor SDK's second stage and partition table, which a chip starts before our code |
| `registers/` | the register model, its render and its checks; `cli/` is `cargo registers` ([generation](registers/generate/README.md)) |
| `link/` | the linker scripts' engine |
| `image/` | the image pipeline: bundle format, build, checks, stack analysis, ESP-IDF; `linker/` is the image linker rustc runs, `path/` what runs for the frames of a role and the cache it runs through |
| `repository/` | the code an image is made of and the programs that make it: `checkout/` this checkout and Git, `toolchain/` the pinned toolchain's programs, `owners/` whose work a function is by its package |
| `regulatory/` | `cargo regdb`: the regulatory domains' data against wireless-regdb, and its render |
| `pins/` | what comes from outside: `artifacts/` reads and fetches the vendor pins, `cli/` is `cargo pins` |

It stands on `portable/`, `analysis/` and `host-os/`, uses no code of a chip but in
tests that hold what it makes against that code, and opens no board. What fetches
or starts a program (`pins/`, `image/esp-idf`) is reached by no recipe. `cargo fw`, which also
speaks to boards, stands above it: [`tools/fw`](../tools/fw/README.md).
