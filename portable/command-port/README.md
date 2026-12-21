# Command port transaction (command-port)

`oer-portable-command-port` holds one transaction of a memory controller's
command port, whatever device is behind it: the command, the address, the
dummy cycles and the data, and the mode that names the lines and clock
edges of each phase. A device (`devices/`) builds the transactions of its
commands; a chip's port block runs one to its end. The values perform no
access and name no chip and no device.

The mode is the transaction's type: `OctalDdr` (8D-8D-8D) or `SpiMode`
(1S-1S-1S to 1S-4S-4S). A port takes the transactions of the modes its
devices send and has no arm for another; a device's commands are of one
kind, which its facts' render checks.

Each length is held less one in a bounded index, as a port's length fields
take it; a port checks at compile time that its fields hold every length.
Each mode's `longest_cycles` counts its longest transaction, from which a
port's user names the bound of one transaction's wait.

Its readers: the PSRAM's command port block (`chips/esp32s31/ip/memspi3/block`)
and the PSRAM device (`devices/ap-octal-psram`).
