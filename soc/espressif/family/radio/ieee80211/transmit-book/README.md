# The book of a port's transmit buffers

The port holds the transmit buffers for the installation's life, but for the blocks that a role has for good; this
crate is the order kept over them, as `receive-list` is for the receive
ring. Its state is plain data: the engine's record a buffer and the
device's answer to its lay (both carried, never read), a list for each logical queue
of the engine (a type of its own that names its place, `TxQueuePlace`, and its
access category), how many buffers are lent for each, and the free list. A buffer is free, has a
frame, or is out: for a queue, for a block, or for nobody. That is the list it is on, with the next one there
in it, and one function writes both (`Buffers::becomes`). The memory is the device's type (`DeviceTypes::Memory`),
which the device gives to the book once, as it is claimed (`Book::give`). An access category has one of the
device's hardware queues, fixed where the book is placed; several
categories may share one, and the queues of a category share its. A queue costs
four octets.

The book implements the engine's side of the port contract
([`TxPort`](../../../../../../protocols/ieee80211/contracts/lower-mac/README.md)):

- **lend** takes the free list's head and gives its memory out with its index and the
  length of its frame's front (`Room`, two words over a reference), for a queue;
- a room of one arena with the received units takes a unit's buffer for its own (`Exchange`), where
  the unit's payload lies behind a front of the same length; the book sees nothing of it, for each
  place still has one buffer;
- **lay** has the memory back: the engine is given the queue and the front's octets,
  the device completes the buffer as the frame's seal asks, and it is linked at its
  queue's tail, so a queue's order is that of its lays; what the device answers of the
  lay stays with the frame, which goes to the device with it at each link;
- **unused** and **disown**: a buffer that comes back unused, or that was disowned
  while it was out, is free; **rooms_out** counts those that are out for a queue's frames, whoever
  they were lent for;
- **lend_block**, **lay_block** and **block_unused** do the same for a buffer that is lent for no
  queue (`Block`): the lay names it. **block** makes one in place of `give`, for a role that has it from one
  installation to the next. `home`, the proof that an installation's buffers are back, counts none;
- **publish** asks the engine's publication of the head's record which
  PPDU it begins and, for an aggregate, of each next record whether it
  joins. A chain is of one seal: the book compares it, once for every device, and a frame of
  another ends the chain unasked. A sealed chain's key is asked of the head's record as it
  starts; an open chain starts without one. The device links the frames by index as they come and starts the
  chain with the book's value of it (`Chain`: its queue, its count and its last frame),
  which it carries as a generic parameter it cannot make, and with the protection, the contention and the lifetime the publication gives
  once before the start (`Publish::protection`, `Publish::contention`, `Publish::lifetime` of
  the frames the device linked);
- **prepare** links in the same way the frames behind the chain that the hardware queue has out, and
  the device keeps the linked chain beside that one (`Rests`), as plain values: there is no ready chain
  without one ahead of it, by type. **ready** and **unprepare** read it and let it go; a withdrawal and
  a rewrite of its queue let it go first;
- **settle** first lets the ready chain go (`Settled::next`) where the engine says that the one ahead
  was acknowledged whole, once the device has read all that the hardware says of the end, for the
  start writes over the same words. It
  asks the device which chain ended, one the stop ended among
  them, and settles it; one with nothing to settle yet hides no other:
  the device gives the chain's value back with what went of the
  publication it was linked with and its end, of one kind by type (`Sent`:
  a single's end, or an aggregate's with its BlockAck's report), and the
  book answers the engine's settlement with the queue and the
  chain as it went, then asks it of each frame: one that leaves goes to
  the free list, one kept is marked Retry where it lies;
- **rewrite** lends each frame of a queue that waits, behind the chain out of it,
  to the engine, oldest first: its record, which the engine writes too, and its MPDU, which goes
  on under another key. As a withdrawal it touches nothing the hardware reads, and waits for no air;
- **withdraw** takes the oldest frame of a queue that waits: the first behind
  the chain out of it, else its head. A chain's frames are the front of its
  list and none is unlinked before its settlement, so a withdrawal and a lay
  into the buffer it gave touch no descriptor the hardware reads;
- **queue** reads a queue at once and changes nothing: the frames in
  its list (the list keeps its length as it links and unlinks a buffer) and
  the frames of the chain out of it, zero when its hardware queue's chain
  is another queue's; **air** reads a contender's hardware queue (free,
  or out until its chain is settled).

The book reaches the hardware only through a `Device` of the chip's atoms,
which keeps what the hardware holds: a hardware queue free, sending a
chain or holding an ended one (`AirIs`), each chain the value the book
gave its publication, which a read of the air answers. A frame is written
by the device's `lay` and by its `rewrite`, each of a buffer that no chain holds,
which the book knows: its lists say which frames a chain has. The device is lent the
buffer's memory for both. A `rewrite` lends the
MPDU as long as its lay's answer says, to the engine's settlement, which sets Retry
in a kept frame once its chain is detached, and to the engine's own rewrite. A
hardware queue's free view links a chain that starts, and the device gives
it only while that queue runs no chain; the view of a queue with a chain out links one that rests. Nothing writes a frame while the hardware reads it. A hardware queue
that holds an ended chain the device must let go gives nothing from then
on: its device raised the port's indication, and the stop takes it down.

One branch the book's own order excludes: a buffer that a list holds and that is not
`Here` (`Buffer::here`). It is not silent, since a frame kept without its Retry bit, or
one that goes on under a new key with an old packet number, would go on the air: the
frame leaves its list and is told as lost, and its buffer is free once it comes back.

The device's stop ends each chain on the air as aborted, its end not
known, and leaves every list as it was: no frame is dropped. The engine
settles those chains and withdraws what rests, so every buffer is free
again before the next start.

The tests run the book over a model of the device: every order of the
operations to depth six over one hardware queue that two queues of one
category share and over two hardware queues, each checking that every buffer is in
exactly one list or lent, that no frame is lost or doubled, that each queue's
order holds and that no byte changes on the air; and to the same depth with buffers out between the
lays, given back in any order, unused and disowned. `tests/plane.rs` runs the data
plane (`oer-protocols-ieee80211-core-datapath`) over the book and a model of its
device: what the plane lays goes out as it wrote it, and each frame's record
comes back to it.

The crate is sans-IO: no `unsafe`, no panic path.
