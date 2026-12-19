# oer-portable-hand-over

The hand-over between two contexts that preempt each other.

## The contract

- **A place in a static.** Every form is a `const`-made value placed in a
  static, split once into its two ends (`split(&'static mut self)` or
  `split(&mut self)` on a place the composition holds for the image's
  life). Each end is held by its one context; neither is `Clone`.
- **No lock and no waker inside.** Each word of the place is written by
  the side its state names, through atomics; no context waits for the
  other, and a higher context never spins on a lower one.
- **The wake is apart.** A form never wakes its other end. The side that
  must be entered again is pended by the one that changed the place, with
  a pend whose raisers its type names (a level task's `Pend`, a handler's
  witness). A form that wakes through wakers is built over these
  (`oer-portable-memory`'s `WakingSpscQueue`), outside this crate.

## The four forms

| Form | What moves | A full place |
|---|---|---|
| `AffineSpscQueue<T, DEPTH>` | values of `T`, one way, in order; the sender may reserve a slot (`try_reserve`) before it gives up its value, and send through the permit | `try_send` gives the value back; `try_reserve` gives no permit. In a queue whose depth is the number of values that can enter it, neither happens. A queue of depth one keeps the first value sent: a reservation refused means "an earlier value is kept" |
| `Latch<S>` | a set of facts (`LatchSet`), ORed in by one raiser, taken whole by one reader | never full: a raise after a take is the next take's |
| `Circulation<T, DEPTH>` | `DEPTH` tickets, the buffers' handles of a memory: down by a queue, each with a value of `T`, in order; up by a latch, by their index alone. A split takes a `Grant` of a fresh brand (`generation`) and mints the brand's `DEPTH` tickets; the reunion takes the down queue's two ends, the latch's reader and every ticket and gives `Whole`; the latch's raiser stays with the port it was given to and ends with it | never full: the queue has a cell and the latch a bit for every ticket of the brand, so `send` and `raise` answer nothing. **One circulation a brand**: a second circulation takes a scope of its own (two types cannot be proven different at compile time; a scope's fresh lifetime can). At most 32 tickets, the latch's word, checked when the place is built |
| `Question<W>` | one question, and its answer of `W` words | the permit to ask (`Ask`) is taken by the question and comes back only with the answer's take, so a second question before the answer cannot be written |

## One layout of the cursors

A queue's two cursors are plain atomic words beside its slots, with no
padding to a cache line. Padding a cursor to a line keeps two harts from
moving one line between their caches; on the chips this crate serves
there is no such line to move. On the ESP32-S31 the two harts share one
L1 data cache (ESP-IDF `cache_ll.h` at fff9895c: the data cache's line
size answers for `cache_id 0` alone, `:866-875`; one
`L1_DCACHE_SHUT_DBUS0` gates every core's data path, `:951-1013`), and a
place in SRAM (`.critical.*`) is not cached at all. A chip whose harts
each have a data cache brings its own layout with that fact.

## `unsafe`

The queue is this crate's one `unsafe` home: its slots are `UnsafeCell`s
entered by the side the cursors name, and `AffineSpscQueue` is `Sync` for
`T: Send`. Each site carries its `// SAFETY:`. A cell is written at one
site, for a permit (the consumer's cursor shows it read) and for a
circulation's ticket (the brand is the queue's alone and its tickets are
`DEPTH`). The latch, the question and the circulation forbid `unsafe`
(`#![forbid(unsafe_code)]` in their modules).
