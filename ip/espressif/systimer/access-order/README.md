# The order of the system timer's accesses

`oer-ip-espressif-systimer-access-order`: how every context reads the counter
of Espressif's system timer, and how a comparator is loaded. It names no
register: the words are the traits `CounterLatch`, `AlarmTarget` and
`AlarmPart`, which `../block/` fulfils.

| File | Holds |
|---|---|
| `src/counter.rs` | `read`, `count` and `check` over a `CounterLatch`; the types of the axis, `Count`, `Counts` and `Rate` |
| `src/alarm.rs` | `arm` and `silence` over an `AlarmTarget`, and what a load came to, `Loaded` |

A strobe settles within 64 polls of the latch's valid flag, and a read is
verified within 16 rounds of LO, HI, LO; a read that is not gives a floor
instead. The counter's rate is its chip's: `CounterLatch::RATE`.
