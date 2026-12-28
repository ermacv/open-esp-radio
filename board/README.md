# One board

What the host does with a board that is plugged into this computer. Nobody
needs more to write one's own board and read its console: nothing here knows
of a stand file, a lease or a hub. Who uses which board of a laboratory, and
how its power is switched, is `lab`'s, which stands on these crates.

| Package | Holds |
| --- | --- |
| `identity` (`oer-board-identity`) | What a board says of itself, as text: `DeviceId`, its MAC in one canonical form, and the line its ROM prints at a reset (`rom`). It opens nothing, so whoever names a board or reads its console takes it |
| `device` (`oer-board-device`) | The operations on it, by module |

| Module of `device` | Owns |
| --- | --- |
| `discovery` | The attached USB serial ports, a board's port by its MAC (its `/dev/serial/by-id` link) and the MAC behind a port |
| `device` | The attached boards by MAC, port or as the only one, and the chip a write or a probe last saw on each |
| `boards` | The Espressif USB Serial/JTAG boards attached to the host, from sysfs: each one's USB location, MAC and tty |
| `port` | `Port`, the one opener of a serial line: by path with `Settings` (line rate, read timeout, modem lines `Kept` or `Released`, how long a busy open is retried); reads, writes, RTS/DTR, clearing input and the descriptor, no protocol. The console, resets, the flash writer, and whoever reads a console open through it |
| `flash` | The one flash writer: an image bundle's segments through one espflash library connection for the chip its profile names, retries of a failed serial link, unchanged segments skipped after an MD5 comparison, the OTA selection last |
| `reset` | The USB Serial/JTAG openers and resets: into the image, and into the ROM's download mode |
| `examine` | A board that stopped answering, looked at by its JTAG without a reset: each hart's registers, why the chip last reset and how far its boot came |
| `openocd` | The one OpenOCD: located in the ESP-IDF tools of the shared cache; reset, register and word reads without a reset |
| `console` | The one serial line reader and its bounded reads |
| `host` | What this host could not be read (`Unreadable`: a path of sysfs, `/dev` or the ESP-IDF tools, or the serial ports' enumeration) with its next step; absence is an answer only where it is the fact asked |
| `hold` | Who uses a board now, for programs that do not ask one another: a lock on a file of the board's in the user's runtime directory, with the holder's words in it. The kernel ends it with the process |
| `image` | A write with its receipt: what a board's flash holds, by digest |

`image::write` takes the board's `DeviceId`, reads a verified bundle snapshot
once, voids the previous receipt before the write and publishes the new one
only after the whole write succeeded. No operation here takes the board's hold by itself: whoever uses a
board holds it (`hold`) from before the first operation to behind the last.

A read of the host that fails is a refusal, never "nothing there": a sysfs
that cannot be read lists no board as absent, an enumeration of the serial
ports that fails is no board off USB, and a console that cannot be opened is
no empty console. A board without a `/dev/serial/by-id` link is reached by its
enumerated port: an absence, not a failure.

```console
cargo test -p oer-board-identity -p oer-board-device
```
