# Espressif's system timer (block)

`oer-ip-espressif-systimer-block`: the latch of a counter that every context
reads for the time, and three comparators. The unit names no chip: it
stands on `portable/` and on the order of its accesses beside it, and its registers come from its own facts.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `SYSTIMER`: its registers, its interrupt outputs and its dictionaries |
| `../facts/unit.toml` | the clocks and the reset it asks for, its six divisions, the interrupt outputs its events serve, and the words no division holds |
| `../facts/sources.toml` | what they cite, the stand's records of the block among it |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/timer.rs` | the block over its divisions: `SystemTimer`, whose `start` writes the comparators' shared words once and gives `Started`; `Target0`–`Target2` and `Interrupt0`–`Interrupt2`, a comparator's two parts; `Counter`, the latch; `Enables`, read alone |

`../access-order/` holds, without a register, the order over these atoms: the
verified read of the counter and what a load of a comparator comes to. Whoever may
not know a register (the boot, the executor, the composition) takes that part alone.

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
