# Espressif's timer group (block)

`oer-ip-espressif-timg-block`: two timers, a main watchdog and a frequency
counter. The unit names no chip: it stands on `portable/` alone, and its
registers come from its own facts.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `TIMG`: its registers, its interrupt outputs and the access form of its two configuration words |
| `../facts/unit.toml` | the clocks and resets it asks for, its six divisions, the interrupt output each handler's division serves, and the words no division holds |
| `../facts/sources.toml` | what they cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/timer.rs` | a timer's states: `stop`, `arm` and `enable_alarm`, each with the caller's `Divider`; the enable word's two values: timer 0's lane alone, and none |
| `src/alarm.rs` | timer 0 as a one-shot alarm: `Alarm`, off; `AlarmOn`, its guard, which starts the counter from zero, moves the target on it and stops it; `AlarmInterrupt`, the handler's part; `Target`, an instant of the alarm's counter |
| `src/watchdog.rs` | `MainWatchdog`: its stop |
| `src/lib.rs` | `FrequencyCounter`: a count of the crystal's cycles over a slow clock's |

## What a chip adds

- **Its instances.** Each is a type with a base (`oer_portable_machine_mmio::Instance`);
  a division stands at `At<I>`.
- **The interrupts.** `registers::Outputs` asks the instance for the source of
  each output. An instance that gives none has no interrupt handler's part:
  the use does not compile.
- **The clocks and resets**, bound by role in the chip's register model.
- **The owners.** The chip's policy names a division for each part it gives an
  owner. A division it names in no part is held by nobody: a group with one
  timer has no owner of `Timer1`.

The PAC of the chip claims the words; this crate divides them.

## The alarm

`Alarm::on` stops the timer, clears an old event and enables T0's lane and no other, once. On, the alarm
is armed by the timer's own words: `start` counts from a fresh zero to a target, `move_to` gives the
running counter another without a stop, a reload or a divider reset, `disarm` stops it. The guard's
end masks, stops and clears. The enable lets nobody in: who switches the alarm on opens the handler's
line behind it and closes it before its end.

Both operations take a `Target`, an instant of the alarm's own counter in microseconds from its last
start. A delay becomes one by `Target::after_start`, which clamps it into the 54 bits of the alarm
words, so no operation refuses. That the counter counts microseconds is the chip's divider's to say
(`Microseconds`), made of the clock that it drives the timer by.

What the stand showed of it is in `../facts/sources.toml`: a start behind an alarm that came keeps the
event (`HW23_S31_TIMG0_RELOAD_20261027`), an alarm at a count that the counter equals or has passed
stays quiet while the counter stands and comes as it runs (`HW23_S31_TIMG0_COMPARATOR_20261027`), and the handler's clear works with the lane enabled or not
(`HW7_S31_TIMG0_20261026`). None of them bounds the time from the target to the handler.

## A timer's configuration word

`T0CONFIG` and `T1CONFIG` hold a self-clearing bit, a write trigger and a bit
the hardware also writes, so no read-modify-write may write them back. Their
facts say so (`stored-whole`), and the one store the render gives takes a
struct of every named field: a store that leaves a field out does not compile.
The reserved bits keep the value read.
