# Lab records

`oer-lab-records` holds the records the stand's programs exchange and
store, below every one of them: the LAB service and its scheduler
(`oer-lab-arbiter`) write them, the client's protocol
(`oer-lab-client`) carries them, and `cargo stand`, `cargo fw`, `cargo
hil`, the HIL harness and the lab router read or fill them.

A record is a value and its form: its fields, its JSON (field names, tags,
order) and its text (`Display`). Its methods answer from the value alone.

| Module | Records |
| --- | --- |
| `claims` | What a lease claims (`Claim`, `Mode`, frequency ranges in `claims::spectrum`), and when two sets conflict or one covers another |
| `owner` | The owner a lease is charged to (`Owner`) |
| `readiness` | A stateful resource's readiness and what it may put on the air |
| `journal` | The board journal's events (`BoardEvent`) and the image written into a board (`ImageIdentity`) |
| `health` | A board's health in the stand's report |
| `history`, `preempt` | A completed lease, its outcome and who preempted it |
| `maintenance` | A board, or the whole stand, out of service |
| `status` | The stand's report for `cargo stand queue` |
| `router` | The operations a client asks of the lab router |
| `laptop` | The operations a client asks of the laptop's Wi-Fi radio |
| `phone` | The operations a client asks of the lab's phone, and their results |
| `station_link` | The router's view of one station's link and its AP queues (`queue::window`) |
| `unknown` | The fields a newer build wrote, kept when an older one rewrites a stored record |

What may not enter: a file, a socket, a process, the environment or a
clock; the queue, the balances or any decision a writer makes with a
record; and any dependency but `oer-lab-model`, `serde` and
`serde_json`. The files that store the records and the code that decides
with them stay with their writers: the arbiter's directory, journal and
history (`oer-lab-arbiter`), the owner registry (`oer-lab-client`'s
`owner`), and the router's parse (`oer-lab-router`).

`tests/forms.rs` holds the JSON of one value of each variant of every
record: a change of a form fails it.

```console
cargo test -p oer-lab-records
```
