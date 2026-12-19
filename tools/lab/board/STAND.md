# HIL board I/O

`oer-tools-lab-board` is everything the host does to a board of the stand. It
encodes nothing (the image pipeline, `oer-tools-image-build`, builds every bundle),
leases nothing and journals nothing; the LAB service (`oer-tools-lab-service`),
its one caller, puts them together for its clients.

| Module | Owns |
| --- | --- |
| `ports` | The attached USB serial ports, a board's port by its MAC (its `/dev/serial/by-id` link) and the MAC behind a port |
| `port` | `Port`, the one opener of a serial line: by path with `Settings` (line rate, read timeout, modem lines `Kept` or `Released`, how long a busy open is retried); reads, writes, RTS/DTR, clearing input and the descriptor, no protocol. The console, resets, the flash writer, the DUT link's captures and the peer consoles open through it |
| `flash` | The one flash writer: an image bundle's segments through one espflash library connection for the chip its profile names, retries of a failed serial link, unchanged segments skipped after an MD5 comparison, the OTA selection last |
| `Board` | A board of the stand file, for any chip: its console without a reset, its receipt, its hub power and a reset through it (`power_reset`); no chip profile is read |
| `ProfiledBoard` | A `Board` whose chip has a profile (`Board::profiled`): a write of a bundle over USB (`flash`), `start` as the bundle's `start`, the ROM's `start-after-write`, says, its reset ladder's rungs, `reset(path)` through RTS, JTAG, download entry or power, a console opened by a reset and the proof of power loss; a board off USB is put into the ROM's download mode before a write |
| `reset` | The USB Serial/JTAG openers and resets: the rungs of a board's reset ladder, which the LAB service takes after a lease and `cargo stand board reset` names |
| `openocd` | The one OpenOCD: located in the ESP-IDF tools of the shared cache; reset, register and word reads without a reset |
| `boards` | The Espressif USB Serial/JTAG boards attached to the host, from sysfs: each one's USB location, MAC and tty |
| `hub` | The hub port that powers a board, found from its USB location and `uhubctl`'s status, and whether the board's place and the stand file's hub policy let it be switched off |
| `power` | Hub port power through `uhubctl`: on, cycles and the proof of power loss; what powers a board (no `power` in its ladder, its port, or why the port is unknown); its report's parser is `oer_tools_lab_model::hubs`, which refuses a report at its first line that is neither a hub's header nor a port |
| `console` | The one serial line reader, bounded reads and the ROM's reset line |
| `host` | What this host could not be read (`Unreadable`: a path of sysfs, `/dev` or the ESP-IDF tools, or the serial ports' enumeration) with its next step; absence is an answer only where it is the fact asked |

A board's start policy belongs to its chip profile: `reset` (the writer's
hard reset starts the image, esp32s31) or `power-on` (the writer leaves the
ROM in its download mode; a power-on reset of the board's hub port starts
the image, an RTS reset on a board whose reset ladder has no `power`; an RTS
reset out of download mode starts an esp32c5's image with its USB console
silent). A board whose ladder lists `power` on a hub port that is not found
(not attached, `uhubctl`'s report unread, the hub's policy refusing it, or
sysfs unreadable) is refused there with the cause: its image stays written
and not started.

A read of the host that fails is a refusal, never "nothing there": a sysfs
that cannot be read lists no board as absent and switches no port, an
enumeration of the serial ports that fails is no board off USB (so no
download entry by power), and a console that cannot be opened is no empty
console. The two second ways that stay are taken only on an absence: a
board without a `/dev/serial/by-id` link is reached by its enumerated
port, and a reset whose own read held no ROM line has its console read
again once its port is back. A board's restart takes the first rung of its
ladder and only it: a ladder without a reset is refused, and a rung that
fails is the failure by its name (`RestartFailed`), carrying the rung's own
error, which says whether the board was touched; no other is tried.

```console
cargo test -p oer-tools-lab-board
```

## Hub port power without sudo

Facts of the stand's Linux hosts, from stand use 2026-09 to 2026-10 (records
outside this repository).

The stand's hubs are a cascade of Realtek RTS5423/RTS5411 hubs (USB 2 and
USB 3 halves). The rule `stand/udev/52-oer-uhubctl.rules` lets the `uucp`
group run `uhubctl` on them and nothing else; install it as
`/etc/udev/rules.d/52-oer-uhubctl.rules` with sudo and reload udev
(`cargo stand doctor` checks the right it gives: `uhubctl` reaches every
stand hub without sudo):

```udev
SUBSYSTEM=="usb", DRIVER=="usb", ATTR{idVendor}=="0bda", ATTR{idProduct}=="5423|5411|0423|0411", MODE="0660", GROUP="uucp"
SUBSYSTEM=="usb", DRIVER=="hub", ATTRS{idVendor}=="0bda", ATTRS{idProduct}=="5423|5411|0423|0411", RUN+="/bin/sh -c 'chgrp uucp $sys$devpath/*-port*/disable; chmod g+w $sys$devpath/*-port*/disable'"
```

- After a port returns, udev took up to 1 s to give it back to the group;
  a board took up to 15 s to re-enumerate after a reset.
- **Port 2 of the top hub** (USB 2 location `3-8`) reports `off` but keeps
  its power (checked 2026-10-02): mark it `keeps-power`. A power cycle there
  fails with "did not cut power". Not rechecked with a board in it.
- A wedged ESP32-C5 USB console (EPIPE on writes and on RTS/DTR, the device
  enumerated as `303a:1001` without string descriptors) recovered only by
  cycling that board's port (2026-10-03).
- There is no UART bridge to EN/BOOT: recovery is a port power cycle and a
  quick entry into USB-JTAG download mode.
