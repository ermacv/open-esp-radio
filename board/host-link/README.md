# The computer's half of the host link

`oer-board-host-link` is the computer's end of one board's serial line: it speaks
[the link](../../protocols/host-link/wire/README.md) with the program on the board, tracks the
boot that its frames belong to and gives each request its response. It knows what every program is
asked by itself and nothing else; every other message is a payload
that a call reads as its request's response type. It stores nothing.

| Item | Owns |
| --- | --- |
| `Link::start` | The worker thread that owns the serial line the stand opened, and the clock every wait of a caller is bounded by (`oer-os-clock`'s `HostClock` in production) |
| `Link::boot`, `Link::running_boot_id` | The running boot: its own Hello, or the one it says when asked `HELLO_ASKS` times at `hello_ask_spacing` (the timeout in `HELLO_ASKS` + 1 steps), the asks a boot needed counted in its `BootStats::hello_asks`; the boot whose Hello came, without asking |
| `Link::call`, `Link::call_told` | One request and its typed response or `Rejected`, in a slot reserved before the request leaves; `NotSent` when it did not leave the host, `Unconfirmed` without a response, `Rebooted` when a frame of another start arrives. `call_told` gives the octets of a response that borrows them |
| `Link::hello_again` | Whether a boot is there still, and who it is |
| `Health` | What came over the line piece by piece (frames, text, torn and corrupt pieces), boots seen, the running boot's and the last ended boots' missing and unawaited messages, lost diagnostic lines |
| `LogReader`, `Heard` | What a program says of its log, read from its frames, and shown as text by the table of the image that spoke and by no other: without it a line is the number of its text and its values |
| `Link::take_notes` | The device's `OER-DIAG` lines rendered as text and how many were lost; a garbled one stays visible as `OER-DIAG-ERROR`. The lines of the log beside them, as `Heard` |

Every queue is bounded. Host frames wait in `OUTBOUND_CAPACITY` places and
at most `MAX_PENDING` requests wait for responses; either limit refuses a
request before it leaves (`NotSent`), so sending it again is safe. A device
message that is neither the boot's Hello nor the answer a pending request
waits for (a late answer to a forgotten request, a message the device sent unasked) is counted as
`unawaited` and dropped: the link keeps no message nobody waits for. A
message the device's sequence skipped is counted as `missing`, and one that comes again is not
taken. A frame of another start ends the boot before it at once; which boot runs then, its Hello
says. A new boot
starts its own counters; the ended boot's stay in `Health` for `PAST_BOOTS`
boots. Diagnostic lines keep `NOTES_CAPACITY` lines: a newer one displaces
the oldest, which is counted as lost.

A boot of the identity 0, another version of the frame, or a whole frame that says nothing
fails the link. A late response to an unconfirmed request answers no
later request. Every wait ends on cancellation.

`test-support` provides a simulated device on a socket pair for other
packages' tests. Its link runs on virtual time (`oer-os-clock`'s
`VirtualTime`): time stands still until the device says it
answers nothing to what the link waits for (`Device::unanswered`), which
moves it to that wait's deadline; an answered wait never sees its deadline.
The virtual time reads no host time: a wait nobody declares unanswered
blocks until it is woken, so a missed wake hangs the test and no verdict
depends on the host's time.

```console
cargo test -p oer-board-host-link
```
