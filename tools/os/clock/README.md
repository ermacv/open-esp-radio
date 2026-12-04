# Host wait clock

`oer-tools-os-clock` owns the time a host tool's waits are bounded by, as a
value the caller passes (`WaitClock`): `HostClock`, the host's monotonic
time, in production, and `VirtualTime` (feature `test-support`) in a test.
A wait blocks on its owner's own notification; the clock answers how long
it may block before it looks at the time again, and wakes it when its
deadline comes on a clock the host does not move.

`VirtualTime` stands still until the test declares a wait unanswered
(`VirtualTime::unanswered`): time moves to the earliest deadline of the
waits that block, and every wait at or before it is woken; when none blocks
yet, to the deadline of the next one that does. An answered wait never sees
its deadline. `VirtualTime` reads no host time: a wait that is neither
woken nor declared unanswered blocks, and a missed wake hangs its test. No
verdict depends on the host's time.

`Mailbox` carries the messages of one `Sender` to one reader. `receive`
answers a message already sent whatever the time, `Closed` once the sender
is gone and every message it sent was received, and `Deadline` when the
clock's deadline came first. A message sent to a mailbox that is gone comes
back as `Unread`.

| Reader | Uses |
| --- | --- |
| `oer-tools-hil-link` | `WaitClock` for every wait of a caller; `VirtualTime` under its simulated device |
| `oer-tools-lab-service` | `Mailbox` for a recovery's confirmation, bounded by its deadline |
| `oer-tools-lab-cli` | `Mailbox` for a board's console lines, bounded by the answer's or the capture's time |
| `oer-tools-hil-harness` | `HostClock` for a board's link on the stand |
| `oer-tools-image-cli` | `HostClock` for the link of `cargo fw`'s HIL check |

```console
cargo test -p oer-tools-os-clock
```
