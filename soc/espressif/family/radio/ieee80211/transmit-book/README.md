# The book of a port's transmit buffers

The port holds every transmit buffer for the installation's life; this
crate is the order kept over them, as `receive-list` is for the receive
ring. Its state is plain data: the engine's record a buffer and the
device's answer to its lay (both carried, never read), a link a buffer, a list for each logical queue
of the engine (a type of its own that names its place, `TxQueuePlace`, and its
access category) and the free list. An access category has one of the
device's hardware queues, fixed where the book is placed; several
categories may share one, and the queues of a category share its. A list costs
three octets.

The book implements the engine's side of the port contract
([`TxPort`](../../../../../../protocols/ieee80211/contracts/lower-mac/README.md)):

- **lay** takes the free list's head, lets the producer write the frame
  through the device (with its interface's link) and links it at its
  queue's tail; what the device answers of the lay stays with the
  frame, which goes to the device with it at each link;
- **publish** asks the engine's publication of the head's record which
  PPDU it begins and, for an aggregate, of each next record whether it
  joins; the device links the frames by index as they come and starts the
  chain with the book's value of it (`Chain`: its queue and its count),
  which it carries as a generic parameter it cannot make, and with the contention and the lifetime the publication gives
  once before the start (`Publish::contention`, `Publish::lifetime` of
  the frames the device linked);
- **settle** asks the device which chain ended, one the stop ended among
  them, and settles it; one with nothing to settle yet hides no other:
  the device gives the chain's value back with the
  publication it was linked with and its end, of one kind by type (`Sent`:
  a single's end, or an aggregate's with its BlockAck's report), and the
  book answers the engine's settlement with the queue and the
  chain as it went, then asks it of each frame: one that leaves goes to
  the free list, one kept is marked Retry where it lies;
- **rewrite** lends each frame of a queue that waits, behind the chain out of it,
  to the engine, oldest first: its record and its MPDU, which goes on under another
  key. As a withdrawal it touches nothing the hardware reads, and waits for no air;
- **withdraw** takes the oldest frame of a queue that waits: the first behind
  the chain out of it, else its head. A chain's frames are the front of its
  list and none is unlinked before its settlement, so a withdrawal and a lay
  into the buffer it gave touch no descriptor the hardware reads;
- **queue** reads a queue at once and changes nothing: the frames in
  its list (the list keeps its length as it links and unlinks a buffer) and
  the frames of the chain out of it, zero when its hardware queue's chain
  is another queue's; **air** reads a category's hardware queue (free,
  sending, ended).

The book reaches the hardware only through a `Device` of the chip's atoms,
which keeps what the hardware holds: a hardware queue free, sending a
chain or holding an ended one (`AirIs`), each chain the value the book
gave its publication, which a read of the air answers. A frame is written
by the device's `lay` and by its `rewrite`, each of a buffer that no chain holds,
which the book knows: its lists say which frames a chain has. A `rewrite` lends the
MPDU as long as its lay's answer says, to the engine's settlement, which sets Retry
in a kept frame once its chain is detached, and to the engine's own rewrite. A
hardware queue's free view links a chain and does nothing else, and the device gives
it only while that queue runs no chain. Nothing writes a frame while the hardware reads it. A hardware queue
that holds an ended chain the device must let go gives nothing from then
on: its device raised the port's indication, and the stop takes it down.

The device's stop ends each chain on the air as aborted, its end not
known, and leaves every list as it was: no frame is dropped. The engine
settles those chains and withdraws what rests, so every buffer is free
again before the next start.

The tests run the book over a model of the device: every order of the
operations to depth six over one hardware queue that two queues of one
category share and over two hardware queues, each checking that every buffer is in
exactly one list, that no frame is lost or doubled, that each queue's
order holds and that no byte changes on the air. `tests/plane.rs` runs the data
plane (`oer-protocols-ieee80211-core-datapath`) over the book and a model of its
device: what the plane lays goes out as it wrote it, and each frame's record
comes back to it.

The crate is sans-IO: no `unsafe`, no panic path.
