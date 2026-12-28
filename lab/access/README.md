# The way to a board

`oer-lab-access` is what a program that works on a board knows of a laboratory: the board's own port, or the LAB
service, by one set of operations. `cargo fw` stands on it, and so does the harness of the HIL scenarios.

A command chooses its way once, as it begins (`Way::choose`):

| `--direct` | On this computer | The way |
| --- | --- | --- |
| no | no unit of the service, and nobody at its socket | direct |
| no | the service answers, also that somebody holds the stand | the service: it follows the tree, or the command waits, without a bound |
| no | a unit is there, and no answer within 20 s | refused: the reason, what to look at, and `--direct` |
| no | inside `cargo stand lease` | the service, which holds the board for the command |
| yes | outside a lease | direct; with a unit there the first line says that the laboratory does not see the run |
| yes | inside `cargo stand lease` | refused |

**Installed is a unit's file** (`oer_lab_model::units`), which `cargo stand install` writes and nothing else does. The
service's directories say less: a command that only looked made one.

Then it names its board (`Way::board`: a MAC, a port, a name of the stand file where there is one, or nothing where one
board alone fits), holds it (`Way::hold`) and works on it: `write`, `console`, `reset`, and at last `end`. A `Held` is
the only thing with those operations.

**Both ways hold the board** by [`board/device`'s hold](../../board/README.md): the direct one from before its first act to
behind its last, across a port that closes and opens between; the service from the grant of a lease until the board was
reset behind it. So each is refused by the other's name, also while the port is closed. A program that is not ours is met at
the port, which opens for one: the refusal names it where this user may see it, or says which group may open the port.

**The same is left behind**: the image that was written runs on, and the board's receipt says what it is. One thing differs. A
console that was only joined leaves a board alone on the direct way; behind a lease the service resets it into its image.

**A session** (`Way::session`) holds several boards at once, with the air and the equipment that stand beside them
(`Beside`, in the words of `laboratory`). `Way::has` answers before a build of minutes. The direct way has one board and
nothing beside it, and names what it lacks; the service's is one lease. `Held` has two operations more for it: `carry`, a write unless the
board's receipt says that it runs the image, and `examine`, a look by JTAG at a board that stopped answering, which
needs the OpenOCD of ESP-IDF's tools and says so where there is none.

What the direct way does not have is a laboratory's: no hub's power, no ladder of resets, no journal. A board that is not on
USB is brought back by a person.

```console
cargo test -p oer-lab-access
```
