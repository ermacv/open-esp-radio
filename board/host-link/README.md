# The computer's half of the host link

`oer-board-host-link` is the computer's end of one board's serial line: it speaks
[the link](../../protocols/host-link/wire/README.md) with the program on the board, tracks the
boot that its frames belong to and gives each request its response. It knows what every program is
asked by itself and nothing else; every other message is a payload
that a call reads as its request's response type. It stores nothing.

| Item | Owns |
| --- | --- |
| `Link::start` | The worker thread that owns the serial line the stand opened, and the clock every wait of a caller is bounded by (`oer-host-os-clock`'s `HostClock` in production) |
| `Link::boot`, `Link::running_boot_id` | The running boot: its own Hello, or the one it says when asked `HELLO_ASKS` times at `hello_ask_spacing` (the timeout in `HELLO_ASKS` + 1 steps), the asks a boot needed counted in its `BootStats::hello_asks`; the boot whose Hello came, without asking |
| `Link::call`, `Link::call_told` | One request and its typed response or `Rejected`, in a slot reserved before the request leaves; `NotSent` when it did not leave the host, `Unconfirmed` without a response, `Rebooted` when a frame of another start arrives. `call_told` gives the octets of a response that borrows them |
| `Link::open`, `Link::next` | A stream: the answer that opened it, then its events in their order. The host gives credit for a window and gives it again, by halves of the window, as events are taken, so no more are kept than the window has |
| `Link::hello_again` | Whether a boot is there still, and who it is |
| `Health` | What came over the line piece by piece (frames, text, torn and corrupt pieces), boots seen, the running boot's and the last ended boots' missing and unawaited messages, lost diagnostic lines |
| `Console` | The one reader of what a device says, from its first octet: the ROM's text and the frames of both images, in their order. `cargo fw run`, `monitor` and `decode-console`, and the stand's link, all read by it |
| `Naming`, `Heard` | Each line with the image that said it, [below](#whose-a-line-is), and as text |
| `Functions`, `holder` | Which function of an image's ELF holds an address of code: the one lookup of the host, by which `Held` names the addresses of a line, and the harness those of a crash |
| `calls`, `Functions::chain`, `told` | The calls that an exception ended, from the addresses of code that the chip kept of an interrupt's stack: each frame's size and the place of its return address are read from the function's first instructions. It ends at the interrupt's entry, or says why it is cut. A `Heard` of a `CrashStack` shows it, a line a call; without the ELF, the addresses |
| `Link::take_notes` | What the device said beside its answers, for a `Naming`, and how much of it was lost |

Every queue is bounded. Host frames wait in `OUTBOUND_CAPACITY` places and
at most `MAX_PENDING` requests wait for responses; either limit refuses a
request before it leaves (`NotSent`), so sending it again is safe. A device
message that is neither the boot's Hello nor the answer a pending request
waits for (a late answer to a forgotten request, a message the device sent unasked) is counted as
`unawaited` and dropped: the link keeps no message nobody waits for. So is an event before the
answer that opens its stream: it is of an opening before, whose request may have had the same
number. One of the frames that did not come may have been an event, so a gap ends each open stream
behind the events before it (`CallError::Gap`). An event past the credit fails the link. A
message the device's sequence skipped is counted as `missing`, and one that comes again is not
taken. A frame of another start ends the boot before it at once; which boot runs then, its Hello
says. A new boot
starts its own counters; the ended boot's stay in `Health` for `PAST_BOOTS`
boots. What the device says beside its answers keeps `NOTES_CAPACITY` places: a newer
one displaces the oldest, which is counted as lost.

## Whose a line is

A start has two images, and the number of a text is of one of them. The frame `Stage` says which;
the one that says it may be the one that is lost. So a line whose image is not known waits, and
what came behind it, until a frame tells:

| What comes | The lines that wait are |
| --- | --- |
| the program's first `Stage` | the bootstrap's, by the table that the program names for it |
| a `Stage` that comes again, or the program's `Hello` | of the image that says it from the last gap on, and those of a lane the program's. Another before that gap may be of either image: it is given to no table |
| another start, a second without a word, the 65th line, the end | shown as they are |

A line without a table is shown by what it is: `text 9  42  (no table 5e01a9c3 of the program,
looked in …/texts.json)`. A board that another computer wrote is read so, and never by another
image's table.

An address of code in a line (`Code`) is shown with the function that holds it where the reader
has the image's ELF: `mepc=0x42000044 (runtime app::wait+0x4)`. The names are of the images at
hand. What a start tells of the one before it may be of another image, as the first start after a
flash does; the name is then of what lies there now.

A reset is seen by the ROM's `rst:` line, or by a frame of another start. The first frame of an
image begins with a zero as every other, which ends the text before it. Text shows as soon as its
line ends; between two zeros, where a frame may be coming, it waits until those octets are read,
and behind a frame that was torn a line shows from 12 characters on.

A boot of the identity 0, another version of the frame, or a whole frame that says nothing
fails the link. A late response to an unconfirmed request answers no
later request. Every wait ends on cancellation.

`test-support` provides a simulated device on a socket pair for other
packages' tests. Its link runs on virtual time (`oer-host-os-clock`'s
`VirtualTime`): time stands still until the device says it
answers nothing to what the link waits for (`Device::unanswered`), which
moves it to that wait's deadline; an answered wait never sees its deadline.
The virtual time reads no host time: a wait nobody declares unanswered
blocks until it is woken, so a missed wake hangs the test and no verdict
depends on the host's time.

```console
cargo test -p oer-board-host-link
```
