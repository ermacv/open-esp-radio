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

## The three forms

| Form | What moves | A full place |
|---|---|---|
| `AffineSpscQueue<T, DEPTH>` | values of `T`, one way, in order; the sender may reserve a slot (`try_reserve`) before it gives up its value, and send through the permit | `try_send` gives the value back; `try_reserve` gives no permit. In a queue whose depth is the number of values that can enter it, neither happens. A queue of depth one keeps the first value sent: a reservation refused means "an earlier value is kept" |
| `Latch<S>` | a set of facts (`LatchSet`), ORed in by one raiser, taken whole by one reader | never full: a raise after a take is the next take's |
| `Question<W>` | one question, and its answer of `W` words | the permit to ask (`Ask`) is taken by the question and comes back only with the answer's take, so a second question before the answer cannot be written |

`LocalSpscSender` and `LocalSpscReceiver` are short loans of a queue's
ends within one execution context; their copies publish whole owners and
have no reservation.

## `unsafe`

The queue is this crate's one `unsafe` home: its slots are `UnsafeCell`s
entered by the side the cursors name, and `AffineSpscQueue` is `Sync` for
`T: Send`. Each site carries its `// SAFETY:`. The latch and the question
forbid `unsafe` (`#![forbid(unsafe_code)]` in their modules).
