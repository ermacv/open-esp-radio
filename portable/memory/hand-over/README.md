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

## The five forms

| Form | What moves | A full place |
|---|---|---|
| `AffineSpscQueue<T, DEPTH>` | values of `T`, one way, in order; the sender may reserve a slot (`try_reserve`) before it gives up its value, and send through the permit | `try_send` gives the value back; `try_reserve` gives no permit. In a queue whose depth is the number of values that can enter it, neither happens. A queue of depth one keeps the first value sent: a reservation refused means "an earlier value is kept" |
| `Latch<S>` | a set of facts (`LatchSet`), ORed in by one raiser, taken whole by one reader | never full: a raise after a take is the next take's |
| `Circulation<T, E, DEPTH>` | `DEPTH` tickets, a memory's handles or the permits of commands: down by a queue, each with a value of `T`, and up by another, each with its end of `E`, both in order. A split takes a `Grant` of a new brand, a type, and mints the brand's `DEPTH` tickets; the reunion takes the down queue's two ends, the up queue's reader and every ticket and gives `Whole`; the up queue's raiser stays with the one it was given to and ends with it | never full: each queue has a cell for every ticket of the brand, so `send` and `raise` answer nothing. **One circulation a brand**: a second circulation takes another. A brand is a scope's fresh lifetime (`generation`), which nothing leaves, or a type of one value in the program's life, a right of its series, which the grant uses up (`Grant::of`): so the ends of a static place go to a level's task |
| `Lending<T, N>` | `N` values out and home again, in no order: `Lender::lend` gives one with its way home (`Lent`), a cell of its own. The value stays in its place beside the cells, which are filled once, so one out is a machine word. A second cell a value leads to a third context, which hears of it before its lender has it again: `Lent::hand_in`, and `HandedIn::take` there | never full: the cells are the value's and empty while it is out, so `give_back` and `hand_in` answer nothing, and no other lender's value can enter them |
| `Standstill<C>` | the right to hold the other side still: one side says that it rests until the counter `C` stands at a reading, the other asks for that rest and has it or not. The rester looks at its own work once more before it says yes. A question is taken back by an exchange, as the answer is given, so an answer that comes late holds nobody | nothing is refused for want of room. The side that is held reads the word until it is let go: the one place here where a side waits for the other, and its bound is the holder's |

## The forms that wait

- `WakingLatch`: the latch with a notify for its reader. It tells of what is new alone. A handler's raising end lies in
  its part, and the notify is then the executor's `HandlerNotify`, for a handler calls no waker.
- `WakingSpscQueue`: the queue with a notify for each end (`QueueNotify`): a waker's
  cell, the default, or a level's
  pend. A freed cell tells the sender only while it waits.
- `exchange::Exchange`: a question and its answer, two queues of depth one. Each end is
  spent while a question is in work, so nothing waits for room and nothing is refused.
  An asker with a deadline waits for the answer's arrival beside its own timer
  (`Asked::arrived`): when the deadline comes first the question is still in work, and
  what then is its program's to say. Whoever asks is told also when nobody answers: a reply
  that is let go gives the question back (`LetGo`), and so does an answering end that is
  gone, with that question and each one after it. An application lets a future go, a radio's
  session among them, and runs it anew over the same ends. The question lies in its place
  until `Reply::answer`, one step in which the answering side takes it, gives the answer and
  keeps of the question what it wants, so an owner that goes with a question is never lost.
  **Whoever takes a question or an answer out erases its place**, so either may carry a secret. Every other form
  leaves a value's octets in the cell until the next one lies there.
  `exchange::Line` is the asking end in its owner's place, for who asks again and again by `&mut self`: a wait that is let go
  loses neither the end nor the next answer, for what came of its question is taken first by the next. It is the one such
  wrapper: a handle of an application's, a command of the host's and a secret's asker are made over it.

- `LossyQueue`: the queue of a sender that may not wait and has nowhere to keep a value. What
  finds no room is not made, but lost and counted by the sender, and each value carries the count, so the
  receiver learns how many are missing and where. The other way goes one word, what the
  receiver wishes to be sent (`Wish`): the sender reads it before it makes a value, and nothing
  else is ordered by it.

Ends on two harts wake as ends on one do: a waker reaches its task from any hart. The
place then lies in SRAM, since either hart may write its words at any time. What a handle in
it names has one owner at a time, the hart that holds the handle, and lies where that owner
chose, in cached memory too: where the harts share one data cache, as here, a hand-over
between them asks nothing of it. A device that reads or writes memory past the cache does.

Which notify an end takes says `QueueNotify`.

## One layout of the cursors

A queue's two cursors are plain atomic words beside its slots, with no
padding to a cache line. Padding a cursor to a line keeps two harts from
moving one line between their caches; on the chips this crate serves
there is no such line to move. On the ESP32-S31 the two harts share one
L1 data cache, which each reaches by a data bus of its own (TRM, figure
5.3-3; ESP-IDF `cache_ll.h` at fff9895c: the data cache's line size
answers for `cache_id 0` alone, `:866-875`), and a
place in SRAM (`.critical.*`) is not cached at all. A chip whose harts
each have a data cache brings its own layout with that fact.

## What is checked

The unit tests and Miri run each form in one thread. Between two, every schedule of at
most three preemptions is run by `loom`, with each load free to answer what the orders let
it: the ring, the side that is held still, the ends that wait, the latch and the one that wakes, the lossy queue, the exchange, its question let
go and its answering end gone, and the lending (`src/model.rs`). A slot is the checker's cell there, so two accesses that nothing orders
fail, and a wake that is lost leaves its thread asleep, which fails too. The circulation is
not among them.

```console
cargo test --release -p oer-portable-memory-hand-over --features loom --lib
```

## `unsafe`

The queue is this crate's `unsafe` home. Its slots are `UnsafeCell`s
entered by the side the cursors name, and `AffineSpscQueue` is `Sync` for
`T: Send`. Each site carries its `// SAFETY:`. A cell is written at one
site, for a permit (the consumer's cursor shows it read) and for a
circulation's ticket (the brand is the queue's alone, by its scope or by
`placement::Single`'s contract, and its tickets are `DEPTH`). A value is taken at one site, for a permit too, and for a reply of the exchange,
whose question was seen in its place and stays there until the reply takes it, and looked at in its place at
one, for a reply alone. The latch,
the exchange and the circulation forbid `unsafe`
(`#![forbid(unsafe_code)]` in their modules).
