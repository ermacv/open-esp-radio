# The book of a port's transmit buffers

TRIAL (tasks/701, the form of 9cad984e): the port holds every transmit
buffer for the installation's life; this crate is the order kept over
them, as `receive-list` is for the receive ring. Its state is plain data:
the engine's record a buffer (carried, never read), a link a buffer, a
list a logical queue and the free list. A logical queue has one hardware
queue, fixed where the book is made.

The book implements the engine's contract (`TxPort` of the port
contract's trial): lay, publish, settle, withdraw. It reaches the
hardware only through a `Device` of the chip HAL's atoms, which keeps
what the hardware holds: a hardware queue free, sending or ended, with
the chain's count and logical queue. A waiting frame is written (its
entry at a send, Retry at a settlement) only through a hardware queue's
free view, which the device gives only while that queue runs no chain.

The crate is sans-IO: no `unsafe`, no panic path.
