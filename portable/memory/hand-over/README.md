# oer-portable-memory-hand-over

The hand-over between two contexts: a place both sides see, and what is in flight in it.

## The contract

- **A place in a static.** Every form is a `const`-made value placed in a
  static, split once into its two ends (`split(&'static mut self)` or
  `split(&mut self)` on a place the composition holds for the image's
  life). Each end is held by its one context; neither is `Clone`.
- **No lock inside.** Each word of the place is written by the side its state
  names; no context waits for the other, and a higher context never spins on a
  lower one.
- **The wake is apart.** A form of the table below never wakes its other end. The
  side that must be entered again is pended by the one that changed the place,
  with a pend whose raisers its type names (a level task's `Pend`, a handler's
  witness), or told by a notify the composition names, in the two forms over the
  queue.

## Two kinds of boundary

What the queue's cursors lie in is its one parameter `W` (`Word`). The algorithm
is written once.

| `W` | The ends | `Sync` | `Send` |
|---|---|---|---|
| `AtomicUsize`, the default | may preempt each other, or stand on two harts | the queue, for `T: Send` | the queue and its ends, for `T: Send` |
| `Cell<usize>` | are in one context, as two tasks of one executor: neither preempts the other | never | the queue before its split, for `T: Send`; an end never |

`one_context` names the second kind, with its waker in a cell too. An end that would
leave its context does not build, and nothing there is atomic. A queue of plain values
is `Send` before its split and lies in a static as any other. A place that holds ends of
other queues is not: it is made where it stays, in a `ZeroedStatic<MaybeUninit<_>>` or in
the frame of the task that has it.

Beside the queue it has two forms of cells. `Bell` counts how often something happened,
for one task that waits. `Latest` is the last value one side said, for one that reads it.

## The four forms

| Form | What moves | A full place |
|---|---|---|
| `AffineSpscQueue<T, DEPTH>` | values of `T`, one way, in order; the sender may reserve a slot (`try_reserve`) before it gives up its value, and send through the permit | `try_send` gives the value back; `try_reserve` gives no permit. In a queue whose depth is the number of values that can enter it, neither happens. A queue of depth one keeps the first value sent: a reservation refused means "an earlier value is kept" |
| `Latch<S>` | a set of facts (`LatchSet`), ORed in by one raiser, taken whole by one reader | never full: a raise after a take is the next take's |
| `Circulation<T, DEPTH>` | `DEPTH` tickets, the buffers' handles of a memory: down by a queue, each with a value of `T`, in order; up by a latch, by their index alone. A split takes a `Grant` of a fresh brand (`generation`) and mints the brand's `DEPTH` tickets; the reunion takes the down queue's two ends, the latch's reader and every ticket and gives `Whole`; the latch's raiser stays with the port it was given to and ends with it | never full: the queue has a cell and the latch a bit for every ticket of the brand, so `send` and `raise` answer nothing. **One circulation a brand**: a second circulation takes a scope of its own (two types cannot be proven different at compile time; a scope's fresh lifetime can). At most 32 tickets, the latch's word, checked when the place is built |
| `Question<W>` | one question, and its answer of `W` words | the permit to ask (`Ask`) is taken by the question and comes back only with the answer's take, so a second question before the answer cannot be written |

## The forms that wait

- `WakingSpscQueue`: the queue with a notify for each end (`QueueNotify`): a waker's
  cell, the default; a waker's cell for a wake from below (`PriorityWaker`); a level's
  pend or an executor's signal. A freed cell tells the sender only while it waits.
- `exchange::Exchange`: a question and its answer, two queues of depth one. Each end is
  spent while a question is in work, so nothing waits for room and nothing is refused.

## Beside the forms

- `RequestSlot`: one request at a time from a client to a server and its answer back,
  in one place. The server works on the request where it lies, under a borrow that ends
  before the answer is published; the slot stores no waker. An end let go keeps its
  seat; both idle ends give it back.
- `PriorityWaker`: the notify of a consumer that may preempt the one that tells it
  ([notifications](../../../docs/execution-wakes.md)).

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

The queue and the request slot are this crate's `unsafe` homes. The queue's slots are `UnsafeCell`s
entered by the side the cursors name, and `AffineSpscQueue` is `Sync` for
`T: Send`. Each site carries its `// SAFETY:`. A cell is written at one
site, for a permit (the consumer's cursor shows it read) and for a
circulation's ticket (the brand is the queue's alone and its tickets are
`DEPTH`). The request slot's one place is entered by the side its state names, and it
is `Sync` for `T: Send`. The latch, the question, the circulation and the priority
waker forbid `unsafe`
(`#![forbid(unsafe_code)]` in their modules).
