# Examples

How one comes onto a board: [the first page](../README.md#a-first-program-on-a-board).

Applications on [`oer`](../oer/README.md): each names the capabilities it
uses as features of `oer`, and its chip in one module, its start (`start.rs`). The image
pipeline selects the
board's chip, builds the image for it and links it with the chip's staged
boot (ROM → ESP-IDF bootloader → flash bootstrap → stage two in PSRAM on the
ESP32-S31).

- `formatted-text`: an application whose own task formats text with
  `core::fmt` and calls through a trait object, its stack's size declared. CI
  builds it: its interrupt stacks and its other tasks are proven all the same.
- `log`: an application whose task says a line of its log once a second. The text of the line
  stays in the ELF; `cargo fw monitor log` shows it by the image's `texts.json`.
- `station`: a Wi-Fi station. It joins its network, by WPA3 where that has it and by WPA2 elsewhere, leases an address,
  answers a ping and says in its log where it stands.

## A station that waits for its router

```console
OER_NETWORK=<name> OER_PASSWORD=<password> cargo fw run station
cargo fw monitor station
```

The name and the password come from the environment of the build, and both lie in the image as they are: who has the
image, or the board, has the password. An image built without them says so and joins nothing.

**The program waits for its router for as long as that takes.** A router that starts anew is away for a minute and more, and
a station that tries three times has given up long before. How often a station tries, and what follows, are the program's
numbers, and the library has none of its own:

| | Where | Here |
| --- | --- | --- |
| how many attempts the station makes for one Connect, and for one lost link | `RETRY`, `settings.rs` | three |
| the pause between two of them, which doubles | the same | a second at first, four at the most |
| what the program does once the station is given up | `link.rs` | it says why, rests for ten seconds and asks again, without a last time |

So a router that is back is found within ten seconds and one round of attempts. The log says each time that the network is not there,
or that its password was not taken. The lease needs nothing of the program. **The chip is reset for none of
this.**

`Attempts::Endless` waits as long without the program's help, and says nothing meanwhile: the station tells why an attempt failed
only as it is given up. It is for a program with nobody to tell.
