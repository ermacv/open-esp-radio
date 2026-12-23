# This computer's system

What the system of the developer's computer gives, and nothing of what it is
asked for: no board, no laboratory, no chip, no file of this repository. Of
whose tools they are the packages know one name, the directory of the tools'
state among the user's (`files`' `xdg`). Every root of the computer but
`analysis/` stands here; it stands on `portable/` alone. Another system is supported by
changing this root.

| Package | Gives |
| --- | --- |
| [`files`](files/README.md) (`oer-os-files`) | Files through a value its caller passes (`Host`, or `Memory` in a test), plain writes, JSON Lines, digests, wall-clock stamps, the user's state directories |
| [`process`](process/README.md) (`oer-os-process`) | Programs: how one is started, watched and ended |
| [`clock`](clock/README.md) (`oer-os-clock`) | Waits bounded by a clock the caller passes: the system's, or virtual time in a test |
| `serial` (`oer-os-serial`) | The descriptor of an open serial port |
| `command-line` (`oer-os-command-line`) | How a program tells its own commands and flags (`__command-tree`) |

`process` and `serial` speak to the system through `unsafe`
([the boundary](../docs/unsafe.md#the-boundary)).
