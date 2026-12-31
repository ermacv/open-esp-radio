# A board of the stand

`oer-lab-board` is what the stand adds to a board plugged into this
computer ([`board/`](../../board/README.md)): its hub port, that port's
power, and the stand file's board with every operation on it. It
encodes nothing (the image pipeline, `oer-build-image-build`, builds every bundle),
leases nothing and journals nothing; the LAB service (`oer-lab-service`),
its one caller, puts them together for its clients.

| Module | Owns |
| --- | --- |
| `Board` | A board of the stand file, for any chip: its console without a reset, its receipt, its hub power and a reset through it (`power_reset`); no chip profile is read |
| `ProfiledBoard` | A `Board` whose chip has a profile (`Board::profiled`): a write of a bundle over USB (`flash`), `start` as the bundle's `start`, the ROM's `start-after-write`, says, its reset ladder's rungs, `reset(path)` through RTS, JTAG, download entry or power, a console opened by a reset and the proof of power loss; a board off USB is put into the ROM's download mode before a write |
| `hub` | The hub port that powers a board, found from its USB location and `uhubctl`'s status, and whether the board's place and the stand file's hub policy let it be switched off |
| `power` | Hub port power through `uhubctl`: on, cycles and the proof of power loss; what powers a board (no `power` in its ladder, its port, or why the port is unknown); its report's parser is `oer_lab_model::hubs`, which refuses a report at its first line that is neither a hub's header nor a port |

A board's start policy belongs to its chip profile: `reset` (the writer's
hard reset starts the image, esp32s31) or `power-on` (the writer leaves the
ROM in its download mode; a power-on reset of the board's hub port starts
the image, an RTS reset on a board whose reset ladder has no `power`; an RTS
reset out of download mode starts an esp32c5's image with its USB console
silent). A board whose ladder lists `power` on a hub port that is not found
(not attached, `uhubctl`'s report unread, the hub's policy refusing it, or
sysfs unreadable) is refused there with the cause: its image stays written
and not started.

A read of the host that fails is a refusal here too: a sysfs that cannot be
read switches no port, and an enumeration of the serial ports that fails is no
board off USB, so no download entry by power. A reset whose own read held no
ROM line has its console read again once its port is back. A board's restart takes the first rung of its
ladder and only it: a ladder without a reset is refused, and a rung that
fails is the failure by its name (`RestartFailed`), carrying the rung's own
error, which says whether the board was touched; no other is tried.

```console
cargo test -p oer-lab-board
```

## Hub port power without sudo

Facts of the stand's Linux hosts, from stand use 2026-09 to 2026-12 (records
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
- A port that reports `off` but keeps its power is marked `keeps-power`: a
  power cycle there fails with "did not cut power". **Port 2 of the top hub**
  (USB 2 location `3-8`) cuts it: a board on it read a power-on reset behind
  an off-on cycle (2026-12-07).
- A wedged ESP32-C5 USB console (EPIPE on writes and on RTS/DTR, the device
  enumerated as `303a:1001` without string descriptors) recovered only by
  cycling that board's port (2026-10-03).
- There is no UART bridge to EN/BOOT: recovery is a port power cycle and a
  quick entry into USB-JTAG download mode.
