# Espressif's system timer (block)

`oer-ip-espressif-systimer-block`: a counter that every context reads for the
time, and three comparators as one-shot alarms. The unit names no chip: it
stands on `portable/` alone, and its registers come from its own facts.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `SYSTIMER`: its registers, its interrupt outputs and its dictionaries |
| `../facts/unit.toml` | the clocks and the reset it asks for, its six divisions, the interrupt outputs its events serve, and the words no division holds |
| `../facts/sources.toml` | what they cite, the stand's records of the block among it |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/counter.rs` | the read of the counter over a `CounterLatch`: `read`, `count` and `check`, and the types of its axis, `Count`, `Counts` and `Rate` |
| `src/alarm.rs` | what a load of a comparator comes to: `arm`, `silence`, over an `AlarmTarget` |
| `src/timer.rs` | the block over its divisions: `SystemTimer`, whose `start` writes the comparators' shared words once and gives `Started`; `Target0`–`Target2` and `Interrupt0`–`Interrupt2`, a comparator's two parts; `Counter`, the latch; `Enables`, read alone |

The latch settles within 64 polls of its valid flag, and a read is verified
within 16 rounds of LO, HI, LO; a read that is not gives a floor instead.

## What a chip adds

- **Its instance**, a type with a base (`oer_portable_machine_mmio::Instance`);
  a division stands at `At<I>`.
- **The interrupts.** `registers::Outputs` asks the instance for the source of
  each output.
- **The counter's rate**, its steps in a microsecond: the parameter `STEPS` of
  `SystemTimer` and `Counter`.
- **The clocks and the reset**, opened before the counter is read: the unit
  touches no word of them.

Which hart has which comparator, and when it is loaded, is its user's.
