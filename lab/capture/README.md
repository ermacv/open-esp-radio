# A capture of the air

`oer-lab-capture` listens on a radio of the laboratory's: a monitor interface of its own, a `tcpdump` on it, its stream
and its end. It knows no equipment. Its readers are the router's driver ([`oer-lab-router`](../router/README.md)) and the
observer's in the [service](../service/README.md), over SSH, and the laptop's ([`oer-lab-laptop`](../laptop/README.md)), over a shell of this host.

| Part | What it is |
| --- | --- |
| `Machine` | a shell that runs scripts, and starts one that lasts |
| `monitor::capture` | one capture from its start to its end, over a `Host`, into a `Sink`, by a `Clock` |
| `monitor::shell` | the `Host` of any `Machine`: how it names the radio's PHY and tells the time is given |
| `channel` | a channel as `iw` takes it and says it back |
| `stderr` | the diagnostics of a program that lasts, within a bound |

What a capture does, and what makes it whole, is the page of `monitor`.
