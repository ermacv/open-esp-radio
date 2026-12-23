# HIL hart-1 scenario

Whether tasks on two harts wake each other, over the probe
[`esp32s31-hart-1`](../../probes/esp32s31-hart-1/README.md).

| Case | Asked of the hardware | Passes when |
|---|---|---|
| `wakes-cross` | a wake from another hart marks a task in SRAM and raises the software line of its hart, behind a `fence w, o`; that hart lowers the line, then takes the mark behind a `fence o, rw`. Does every wake come, with both harts at it? | of a million wakes each way at least half found a task that waited, no question took 5 ms, and every answer is its question's |
| `a-hart-that-hangs` | nothing: the program notices by itself | the next start is told the program's own end, `hart-1-silent`, by a software reset |

A question takes microseconds. Where a wake is lost its task waits for the next interrupt of
its hart; the next that is certain comes with the program's own question, a tenth of a
second later, or not at all, and then the run ends the program (`wakes-stuck`).

A run that passes shows that no wake was lost in it. It proves no order of the hardware.
