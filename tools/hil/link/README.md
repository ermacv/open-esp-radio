# HIL link

`oer-tools-hil-link` is the host end of one board's serial line: it writes the
host's frames, decodes the device's, tracks the boot they belong to and
correlates each request with its response. It knows the protocol's `base`
module and nothing else; every other message is a header, a key and a payload
that a call decodes as its request's response type. It stores nothing.

| Item | Owns |
| --- | --- |
| `Link::start` | The worker thread that owns the serial line the stand opened, and the clock every wait of a caller is bounded by (`oer-tools-os-clock`'s `HostClock` in production) |
| `Link::boot`, `Link::running_boot_id` | The running boot: its own Hello, or the answer to `base::GetHello` asked `HELLO_ASKS` times at `hello_ask_spacing` (the timeout in `HELLO_ASKS` + 1 steps), the asks a boot needed counted in its `BootStats::hello_asks`; the boot of the frames seen so far, without asking |
| `Link::call` | One request and its typed response or `Rejected`, in a slot reserved before the request leaves; `NotSent` when it did not leave the host, `Unconfirmed` without a response, `Rebooted` when another boot's frame arrives |
| `Health` | Decoder counters, boots seen, the running boot's and the last ended boots' missing and unawaited messages, lost diagnostic lines |
| `Link::take_notes` | The device's `OER-DIAG` lines rendered as text and how many were lost; a garbled one stays visible as `OER-DIAG-ERROR` |

Every queue is bounded. Host frames wait in `OUTBOUND_CAPACITY` places and
at most `MAX_PENDING` requests wait for responses; either limit refuses a
request before it leaves (`NotSent`), so sending it again is safe. A device
message that is neither the boot's Hello nor the answer a pending request
waits for (a late answer to a forgotten request, an answer of another key
or another session, a message the device sent unasked) is counted as
`unawaited` and dropped: the link keeps no message nobody waits for. A
message the device's sequence skipped is counted as `missing`. A new boot
starts its own counters; the ended boot's stay in `Health` for `PAST_BOOTS`
boots. Diagnostic lines keep `NOTES_CAPACITY` lines: a newer one displaces
the oldest, which is counted as lost.

A frame of boot 0, another framing version or a repeated or reordered device
sequence fails the link. A late response to an unconfirmed request answers no
later request. Every wait ends on cancellation.

`test-support` provides a simulated device on a socket pair for other
packages' tests. Its link runs on virtual time (`oer-tools-os-clock`'s
`VirtualTime`): time stands still until the device says it
answers nothing to what the link waits for (`Device::unanswered`), which
moves it to that wait's deadline; an answered wait never sees its deadline.
The virtual time reads no host time: a wait nobody declares unanswered
blocks until it is woken, so a missed wake hangs the test and no verdict
depends on the host's time.

```console
cargo test -p oer-tools-hil-link
```
