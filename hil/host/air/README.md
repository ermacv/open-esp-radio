# The judge of a capture

`oer-hil-host-air` counts what a monitor capture heard, one row a
transmitter. It reads bytes: a classic pcap file whose frames have radiotap
headers (link type 127), as `Operation::Router` with
`RouterOperation::MonitorCapture` gives it. It knows no equipment, no address
and no scenario: the run gives the stations, and the verdict is the
scenario's.

A row (`Row`) is of the data frames of one station, each once by its sequence
number, counted over its wrap for each receiver and traffic identifier:

| Column | Is |
| --- | --- |
| frames, retries | the frames heard, and the times that one was heard again |
| acked | those of them that an Ack or a bit of a Compressed BlockAck acknowledged |
| unheard | the frames that were acknowledged and never heard: **what the listener's radio missed** |
| ampdus, longest | the A-MPDUs, and the most frames heard of one |
| the lines below | the frames at each rate and width, and of each length on the air with the FCS |

Every other transmitter stands in one row together. The records with a wrong
FCS, those that hold no frame this reads, and the BlockAcks of another variant
are counted apart.

**What makes a capture evidence** is the scenario's to ask, and the table
answers it: the kernel's drops are the capture's own count; `Table::within`
refuses a station whose frames touch an end of the time in which the capture
surely listened (`CaptureReport::listened`); `unheard` is what was lost on the
way to the listener. It is a lower bound: a frame missed with its answer too
leaves no trace here, and the sender's own count has to tell it.

**Its limits.** An Ack names no transmitter and no frame: it belongs to the
frame before it, where that frame asked for one and came no more than 6 ms
earlier, and else to a frame that was not heard, which may have carried no
data. A number heard again without Retry, or later than an MSDU's lifetime of
500 TU, is another frame: its transmitter began its numbers anew. The router's
driver gives one A-MPDU several numbers, so frames nearer than a SIFS and a
preamble, no answer between them, are of one A-MPDU as well.

A file is judged by hand by the program of `hil/host/air-count`: nothing may
depend on a package with a program, and `cargo hil` knows no result.

```console
cargo run -p oer-hil-host-air-count -- <file> --station sender=02:00:00:00:00:01
cargo test -p oer-hil-host-air
```
