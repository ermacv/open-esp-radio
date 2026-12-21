# The book of a port's transmit buffers

TRIAL (tasks/701, the form of 9cad984e as read in 10e05071): the port holds every transmit
buffer for the installation's life; this crate is the order kept over
them, as `receive-list` is for the receive ring. Its state is plain data:
the engine's record a buffer (carried, never read), a link a buffer, a
list a logical queue and the free list. A logical queue has one hardware
queue, fixed where the book is made.

The book implements the engine's contract (`TxPort` of the port
contract's trial): lay, publish, settle (asked by access category, the
chain's logical queue and the hardware's observation answered to the
engine's settlement before any frame), withdraw. It reaches the hardware
only through a `Device` of the chip HAL's atoms, which keeps what the
hardware holds: a hardware queue free, sending or ended. The chain's
logical queue and count are the book's value (`Chain`), which the device
carries as a generic parameter it cannot make and gives back at the
settlement. A waiting frame is written (its
entry at a send, its MPDU at a settlement) only through a hardware queue's
free view, which the device gives only while that queue runs no chain:
the free view's `rewrite` lends a kept frame's MPDU bytes to the engine's
settlement, which sets Retry in them (`Settlement::retry`).

At the stop the hardware queues are taken down first; their proof
(`Stopped`) lets `Book::empty` give every frame the book holds to the
engine as not sent, oldest first a queue, and free every buffer.

The crate is sans-IO: no `unsafe`, no panic path.
