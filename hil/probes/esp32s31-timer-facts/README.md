# esp32s31-timer-facts

Whether a SYSTIMER comparator of the ESP32-S31 takes a new target while it
stays enabled: its enable (`CONF.TARGETn_WORK_EN`) and its interrupt enable
(`INT_ENA.TARGETn_INT_ENA`) written once at boot and never after, each
target written as `TARGETn_HI`, `TARGETn_LO` and the `COMPn_LOAD` strobe.

The image is a staged boot with the boot hart's thread executor, the HIL
console and agent, and the executor's own alarm on comparator 0. The cases run on comparator 1 in the console's commands, on
the boot hart's thread context, each trial with the hart's interrupts
masked. Hart 1 starts during boot, runs no executor and takes no interrupt;
for the concurrent case it loads comparator 2 in a loop, whose interrupt no line is
routed for, polling the raw status.

An alarm is seen by polling `INT_RAW` against the hart's cycle counter
(`CycleCounter::sample`); it is acknowledged through the comparator's
`SystimerAlarmN` part. The ticks are read on the boot hart alone, from the
counter latch. Each trial starts from a reference alarm and counts its
targets from it, writes its target's words before its act and strobes the
load at the act; the first poll of `INT_RAW` follows the strobe with
nothing between, except in the short timer, whose one read of the counter
comes first (`oer-hil-services-timer-facts`).

Between the handlers and the executor stands a level's task with TIMG0 T0 for its timer. It waits as
it is asked, or ends and is started again with what it gave back; in the comparators' cases it waits
for a question.

## Access

Comparators 1 and 2 are the program's own parts of the started timer: a target, and an
interrupt whose cause is read and cleared. The enables, which the comparators share, the
started timer gives to be read (`Time::enables`): `CONF`'s and `INT_ENA`'s.

| Context | Writes |
|---|---|
| the timer's start | `CONF`, `TARGET0..2_CONF`, `INT_ENA`, once |
| hart 0 thread, the executor | comparator 0's target and its load |
| hart 0 thread, the probe | `TARGET1_HI`, `TARGET1_LO`, `COMP1_LOAD` |
| hart 1 | `TARGET2_HI`, `TARGET2_LO`, `COMP2_LOAD` |
| each `SystimerAlarmN` part | its own `INT_CLR` bit |

## Endpoints

| Endpoint | Case |
|---|---|
| `timer-facts/calibrate` | the rate: the cycles of 160 000 ticks between two alarms, measured at the boot, and again at a trial where the boot's missed an alarm |
| `timer-facts/run` | a (`Later`, `Earlier`), b (`AfterAlarm`), c′ (`Behind`), e′ (`Apart`): up to 250 trials, their tally |
| `timer-facts/sweep` | d′: up to 8 trials at one asked strobe offset, each as it happened |
| `timer-facts/short` | h: up to 8 trials at one distance at the strobe, each with its counter read |
| `timer-facts/far` | g′: one target far ahead, over a target still ahead |
| `timer-facts/concurrent` | f: hart 1's loop started or stopped, its counts |
| `timer-facts/level-wait` | up to 8 waits of the level's task by its own timer, each with its times and alarms |
| `timer-facts/level-restart` | the level's task ended, stopped and started again, its polls behind a late pend and behind the start |
| `timer-facts/words` | the enables, read at the end |

Run it with `cargo hil run timer-facts --board <board>` under a lease.
