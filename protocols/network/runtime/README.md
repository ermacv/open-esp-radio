# oer-protocols-network-runtime

The task that owns a network core, and the sockets applications hold. It binds
no executor: time comes from `oer-portable-time-values`, and a composition declares the
task that polls `Service::run`. The port is not the service's: each run is lent it, so a radio may
end and begin while its network rests, and what comes between two runs waits in the port, by its own
bounds.

One task owns the core. A socket's sends reach it by a lane, in their order, and blocks travel by
value. Beside the lane the socket has two bells: one rings for each block it asks for, and one as it
closes. A turn hears both first, then empties the lane, and closes the socket only where the lane is
empty behind that: so a close waits for every send before it. A socket's lanes are its own, so one socket waits for no
other's room. A local producer instead is called by the task itself, in its own
turn: it needs no queue and no block.

`Service::bind` opens a socket in the core and gives the application its end, so a
socket exists only once its service holds the other end. A refused bind changes
nothing and returns the lanes.

Storage with lanes (`SocketLanes`, `LendingLanes`, `SeatStorage`) is made where it stays, by its `place`. It will hold ends of its
own lanes, which never leave their executor, so it is no value to move into a
static: its place is a `ZeroedStatic<MaybeUninit<_>>`, which asks nothing of its type and
leaves nothing in the flash. Its type names the network's brand, and an image's is
one a static can name (`ImageNetwork`, the core's README).

**A place serves one socket after another.** Both ends of a socket's lanes lie in their storage,
and a reference to each is `RestingLanes`: what `place` gives first, what a bind takes, and what
`Service::take_lanes` gives again of a socket that was dropped. It gives them, and with them the
socket's place in the service, once nothing of that socket is left: a turn heard of the drop, its
close and its commands ended, and no observer has the right to a result of theirs. So nothing of an
old socket reaches a new one. A lending socket's are taken by `take_lending_lanes`, whatever is
still lent. All this is between two `run`s, as a bind is.

`Service::place` makes a service, and nothing else does, from the parts of an `Opening`. It lies in a
room of its own, `RoomOf<Service<…>>`: a place for each socket's two halves, the core's and the service's,
and one for the service. Each is made in its place and the service holds them by reference, so none is
moved. What it gives is the handle of the place (`Occupied`), whose end is the service's. An image makes
it in the boot, before any task, and gives the handle to its task once; the types refuse to take it to
another executor.

`run` only drives the service, which keeps every owner, so cancelling it loses
nothing: `run` may start again, or the owner calls `end` (see "The end of a network"). Dropping a
`Service` is another matter: it is the end of the whole network. Pool and brand go, and
waiting sockets and observers end with `SocketClosed` and `Outcome::Retired`.

**What is let go comes home by itself**, a block or the loan of a lent buffer, wherever it is and
whoever has it: its destructor leaves it on the pool's way home, which has room for every one, and
rings (the core's README, "Blocks"). So nobody has to give one back, and no order of ends loses one.
Each end of a lane empties what it receives on as it goes: a socket its answers and arrivals, a
service what it was asked, a seat its rooms and texts. What is sent after the other end has gone is
refused, or let go.

`Socket::send` writes the command into its lane, and that is the acceptance
point: before it a `Refused` with the block, after it one result. Nothing that
takes a block is async, so a cancelled wait never loses one: `credit` and `room`
wait, and `send` does not.

A command's one result lies in its credit, where the
`Observer` reads it with no socket: another task may wait for a result while the
socket works, and a result outlives a dropped socket. `finished` waits and may be
cancelled; `take` consumes the observer, so a result is read once and a credit's
next command is out of its reach. Dropping an observer gives up the result, and
the credit frees when the command has ended, whichever comes last.

The service finds results only where the core tells them, and keeps no table of what runs: a datagram's credit goes into
the core with it and comes back with its end (the core's README, "Work records"). What the port took ends in the turn
that wrote its frame, in the call that did (`Transmitted::ended`); every other end is told as the turn's last step
(`next_end`). A producer's work ends in the same two ways, by its tag. A dropped socket's lanes come back once its close
was told, which is behind each end of its commands, and nobody has a credit of it.

**A service and all who use it are tasks of one executor.** What lies between them is
`oer-portable-memory-hand-over`'s kind for that (`boundary.rs` names it once): no word there is
atomic, and an end that would leave the executor does not build. So nobody meets another
half way through a step, and no call is refused for that.

`Socket::receive` gives an `Arrival`: a datagram, or the word that one this socket sent did not
arrive (`Undelivered`; what it says and what it does not prove is in the core's README). It
comes after its command ended `Accepted`, which says that the port took the frame. A
`LendingSocket` gives it as `Received::Undelivered`, and a producer hears `Produce::undelivered`.

A block comes from the service, which takes a turn. `reserve_ahead` lets a socket hold
as many ready as it says, so a sender runs a batch on one turn. One that says fewer than before
gives back what is ready beyond them, and what comes yet as it is read next. A socket asks for
what it lacks at once, and what it asks for between two turns is one sum. That is never more than its
credits, which are the most it may look ahead. Taking a block
asks again once half the look-ahead is out, ready or asked for, so the next request
goes while the rest still cover the sender. With a look-ahead of sixteen, a sender
taking the same c blocks between two turns of the service never finds none ready after
its first for c of 1 to 10, 12 and 16. Other bursts, and a larger burst after a smaller
one (sixteen after nine), can still find none and wait for the next request. A
look-ahead of one block asks when it finds none. The service grants
them one by one as blocks come free, each chosen anew among the waiting sockets, so whoever
asks for more gains no place. A block counts toward its group from its grant, not
from the asking. Granted blocks stay out of other sockets' reach while they wait, and
a stop or a dropped socket brings them home with the rest of its lanes. A cancelled
`reserve` leaves what it asked for in place for the next one. A close ends what the socket
was still owed, and what it was granted stays its own.

## Publishing

A datagram is told to the port in the turn that takes it. A turn's publishing first raises what is owed
to control and each connection, and all that is ready where a neighbor was written or a link of the port changed
since, or the port is another; then it fills each buffer that the port
lends, until it lends none or the turn's frames are spent. How many those are is the image's
value, `LongestTurn`: 8 or 32. A turn that wrote a frame of video or
voice ends at eight. Before the ninth frame, and each eighth behind that, it looks for received
frames, eight at the most: a turn of 32 takes in as many as four of eight. Where who brings the
frames works beside the network, as its port says (`FrameSource::BRINGER`), it looks once more behind a look that found
so many: a radio on another hart brings a dozen while eight go out. The port is told of what was written at the end of the turn, before the service
yields: so no other task's turn lies between a frame and the port's hearing of it. A turn takes as many
commands of a socket as it may publish, for a frame goes in the turn that took its command, and each
answer to the port counts what lies in the socket's lane yet, so that the port lends for all of it at
once. The port chooses the station and the
priority; among the works that one buffer is for the first goes that the core lists: control
first as listed, then the sockets in turn from the one whose turn it is, one
datagram each. The network chooses no air: a frame that is written goes in the port's queue,
and the port's MAC decides when it goes and charges its attempts (for Wi-Fi,
the station's queues per peer and TID). No await falls between a buffer and
its answer, so a cancelled `run` leaves none unanswered. Raising walks the whole list only for a port
that tells its works apart: one that lends for any work says so to the first.

Where the core is certainly idle (`NetworkOwner::idle`), nothing is walked and
publishing ends. The core is idle when no ARP reply, echo reply or DHCP
message is owed, no socket's running chain has a head (a producer's declared
works among them), and no neighbor entry owes a request: every source
`demands` lists. Each is read in its own state, with no walk of the running
chains; the neighbor table, last, is a look at each of its entries. Work that
runs but is not ready (a datagram waiting for its neighbor) leaves the core
not idle, and its walk finds nothing. The check comes after the producer's
offers, so an offer of the turn is a running work by then.

| Answer | Owners and state |
| --- | --- |
| written | the core commits the work; the next frame goes |
| the work is no longer that work (`Stale`), does not fit the buffer (`SlotTooShort`), or is declined | the work ends as before; the next frame goes |
| no buffer (`NoBuffer`) | the work stays ready and is raised at the port; publishing ends for the turn |
| no link reaches its station (`Nowhere`) | the work ends, a datagram `Unreachable` |
| nothing waits for whom the buffer is (`NothingWaits`) | it goes back unused |

Keys are not the network's: a port whose link is down or has no key lends no buffer. The
core's own state (an address, a neighbor, a lease) is read when each frame is
built: a work no longer that work is `Stale`.

Memory is shared and has two guards. A block counts toward the `Group` of the pool it
was taken for until the pool has it back, so moving it between sockets, or dropping
the socket that handed it over, changes nothing: the charge is on the block, in the
pool, for reservations and received data alike. A group has one limit, set where it
is made, which pins no block. The streams' group alone has blocks of its own ("Streams"),
which no socket is granted and which count as no pressure on the others. When no block is free and a socket under its limit
waits, `MemoryPolicy` may evict: the oldest queued datagram past `evict_after` that
counts toward the group holding the most, and more than the waiter's. It ends
`Outcome::Evicted`, and only datagrams the port has not taken can be evicted, never an
application's blocks. This is pressure, not a deadline: nothing is evicted while none
waits. A block a received datagram cannot have is dropped, and counted as an event.

A block goes home whichever service has its pool by then, or none. A charge lifts when the pool
takes the block, at its next look: in a turn, in a pass of the wait, or before it says that it has
none. Groups belong to the pool and
outlive services: the composition names them where it claims the pool (`NewPool::groups`), each
with its limit, and every service over that pool binds the same `Group` values.

A turn first reads the port's link into the core, then takes commands (its bound, a
lane), the returns and received frames (eight), then, once it has
read them all, asks its producer for offers, chooses work and publishes it (its bound,
over the transmit plan below),
evicts under memory pressure, then hands results and datagrams back. Each part is bounded, so no lane and no port
starves the others, and sockets waiting for blocks take turns. Every exit of a
turn goes through that last part, so at an await
each open work truly was not published.

## Returns and waiting

Returns are what others let go: blocks, and lent buffers back with
their port. Servicing them is a short owner operation: take what
came home as one batch into the accounts of the pool and of the loans, so a
credit frees before the next frame needs it. It runs no command, reads no frame,
chooses no work and builds no frame. The accounts stay with the pool, which the service has: a
destructor enters none. A batch whose blocks came home while a
socket waits for one marks work, and a turn grants it. A turn takes the returns
too, before it reads frames.

After a turn, the service waits, unless the turn left work that no wake
names: a spent budget of frames or publications, a block
evicted, a producer's hold or open budget freed by the turn's own delivery, or a
declining fill that kept the producer's flow out of the rest of the turn. Then it yields and turns again. A useful
turn is never followed by an empty one only to find nothing.

Each pass of the wait registers every source and reads its readiness from
that registration, so whatever comes after a registration wakes the next pass,
and ordinary work is known apart from returns:

| Source | Ready when the pass registers |
| --- | --- |
| stop, each lane | a message waits; a blocked receive lane has room |
| port (`PortWakes::register`) | it says so: a frame not yet taken, a link changed since the last registration, a buffer for what was raised |
| producer (`Produce::register`) | with offers wanted, it says so (data `offer` has not handed out); always, a generation the service has not checked yet, or a hold gone stale, which the service reads itself |
| returns | taken at once, as above: ready only if a block came home for a socket that waits for one |
| time | the deadline (the core's, memory pressure's, the producer's) has come |

A registration returns readiness; it does not wake the caller for it. A pass
with nothing ready waits on, whatever woke it, so a return never swallows
another source's wake, and a stray wake costs one pass and no turn. A wait that
is over at its first poll, by a ready source or by a time already due, yields
before the next turn, so one poll holds at most one turn after a wait. A source
that says it is ready for good therefore costs a turn a poll, and it cannot
hold the executor.

## Streams

A service with TCP is one `WithTcp`: it has the seats of the `SeatStorage` it is lent, over the table
its core was lent, both or neither. One `NoTcp` is without, at no cost. `Seats::open` gives the service's ends of the seats, for its `Opening`.

The service's type does not say how many seats there are, nor how large the table is:
those are the types of the storages alone. So the networks of one image are of one type,
and its code is there once. One without connections has the plan `NoSeats`, no seat and
no kept block, over the core's `NoConnections`.

| Call | What it does |
| --- | --- |
| `Seat::client`, `Client::connect` | opens a connection; its error says why there is none |
| `Service::listen`, `Server::accept` | listens on a port for some seats; the next stranger's connection |
| `Service::take_seat` | a seat that was dropped, again |
| `Connection::halves` | a `Writer` and a `Reader`, for a program that waits for both |
| `Writer::reserve`, `Room::send` | a block of the connection's own to write in; it goes next in the stream |
| `Writer::progress` | asks how many octets the peer has, and whether delivery is delayed (SHLD-9) |
| `Writer::finish` | our FIN; reading goes on |
| `Reader::received` | the next `Text`, `Finished`, `Ended` with the end, or `Gone` |
| `Connection::close` | finishes, and waits for the end as long as it was told, then aborts |

**A connection borrows its seat,** a room and a text borrow the connection. So a seat
has one connection at a time, its lanes come back by the borrow, and no block of one
connection reaches the next. A server of N connections at once has N seats.

**A dropped seat is given again,** by `Service::take_seat`, between two `run`s: as new, a
client's or for `listen`, once a turn or an end heard of the drop. Its share of the kept blocks stays the
seat's meanwhile, so it always has them.

**Blocks and states cross, and nothing else** (`streams/lanes.rs`). The core's handles
stay with the service. A block brings its own link (`BlockLane`, the core's), so rooms and texts go
by lanes that refuse none and have no depth to choose. What the application wants of its connection
and how the connection stands are states, each written by one side and read by the other: a later
one stands for those before it, so a word that nobody read is not in the way. A room or a text that
is let go sends its block home, and a bell tells the
service that the application has one less, which bounds how many it has. An application that leaves
its connection takes all of it out of the lanes in that call, so the next one begins at once.

**A dropped wait loses nothing.** `reserve`, `received` and `progress` take what lies in a
lane, or leave it for the next call. A dropped `accept` still asks: who comes waits in the
seat. `connect` and `close` hold the connection while they wait, so dropped they drop it,
and a dropped connection resets its peer.

**An end stands** until its connection is left, and is read after all the peer's text. The core's place
is free from then on; until then an application holds it only by text it does not read.
`close` answers a text that is unread, or comes later, with a RST (3.6.1, SHLD-3): its
peer is not told that it arrived.

### Whose memory it is

A composition writes its numbers as a `Plan`: for each seat how many blocks it may write in
and have unacknowledged, how many its window has, and how many texts its reader has out;
how many strangers may wait for a seat, and the window of each until then; and what is left
for datagrams. The numbers of a seat are its own, up to the table's `BLOCKS` and
`CELLS`. What follows from them for the storages every plan has as constants (`Sizes`): the table's
places, its largest share, and the pool's blocks. A composition writes those where the storages are,
and the build compares them with the plan.

The table's type has no numbers, so `claim_with_tcp` gives their proof beside it, `Holds`,
which is of the brand's only table. `Kept::of` takes that and the pool as it was claimed, and
makes it keep the sum: nobody has a block of it yet, so nothing refuses. A plan past what the table
holds does not build, nor one whose sum the pool does not hold with the datagrams' number
beside it. So a connection has its blocks from the
start. An application that does not read, write or accept stops its own peer, and takes
nothing of another's. `listen` refuses strangers past the plan's number, since that is said
at run time.

The blocks stay kept for the seats across the ends of the network: the next run's connections have
them as the first's had.

### What a network has from its birth

A composition that knows its first listener and its first socket says them in `Birth`, beside its
`Plan`. `born` claims a network whose table listens already, and `Service::place_with` makes the
service with its socket open; both give the application's ends and refuse nothing, as nobody was there
before and the build compares the numbers. An end closes them as any other: the next run listens and
binds by `listen` and `bind`.

### When the network ends

`Service::end` says each connection's end, `Retired` with the octets its peer has if
nothing ended it before, and then `Gone`. What lies in a reader's lane is still read first.
A service that is dropped says `Gone` alone: nobody knows the count then, and none is
said. No wait outlives either.

## The addresses of a name

A service whose applications ask for names is one `WithNames`; `NoNames` is without, at no cost.
`ResolverStorage::open` takes the right to the core and gives it back with the table of questions, the service's half
of the askers (`Resolvers`, for its `Opening`), and the askers themselves, as many as the composition says.

`Resolver::addresses` asks for one name and waits for its end: the addresses and how long they hold, or why there
are none (the core's README, "The addresses of a name"). It is a handle's one question at a time, by its `&mut`. **A
dropped wait gives the question up:** nothing of it goes any more, and its answer is nobody's. So how long a program
waits is a timer of its own around the call. Without an address the question waits for one.

A network that ends tells each asker `Retired`, one whose question no turn had taken among them. The next run answers
again; a service that is dropped ends its askers for good.

Each name is asked for anew. A program that connects often to one keeps the addresses for as long as they hold.

## Groups of hosts

`CoreBrand::with_groups` has a place for each membership of a socket in a group, and the service of such a right is one with
`Memberships`; `NoGroups` is without, at no cost. Between two runs, as a bind, `Service::join_group` has a socket hear a group, `Service::leave_group` no more, and `Service::to_groups_within` says how far what
it sends to groups goes (the core's README, "Groups of hosts"). A lending socket joins none. A network's end leaves all: the next
run's sockets join anew.

## Lending sockets

A socket receives in one mode, chosen at its bind, and paths never switch
under pressure. `bind` copies each datagram into a block of its group.
`bind_lending::<CREDIT>` lends: a datagram in a buffer the port may lend
stays there, under a loan of the socket's credit from the pool's `Loans`,
and the application receives it as a `Lent` from `LendingSocket::receive`.
The lane holds every loan the credit allows, which a const check proves
when the bind compiles, and the account refuses a credit the pool cannot
hold, or a lender past the `LENDERS` that it has places for, with the lanes returned and nothing changed. A frame the device
copied for its form (`CopyReason::Format`, such as an A-MSDU's MSDU) comes as
a copy in a block of the socket's group; one it copied by pressure is
dropped (`NetEvent::PressureCopy`). A datagram that finds the socket at its
credit is dropped with `NetEvent::NotLent`, and its buffer goes back to the
port at once; a full lent lane is `NetEvent::LentLaneFull`, which the const
check leaves no room for.

Dropping a `Lent` gives its buffer back to the port first and only then
counts its loan back, so a credit frees once its memory has, never at a stop
or an end. The service gives the loan to the account at its next
pass, with no turn (see "Returns and waiting"). An end does not wait for lent buffers: each late one comes home to the
next run, or to `Service::rests`, which waits for them all.
The account is the pool's, so a loan of an earlier
run counts against the next one's credits until it returns, and
nothing expires.

## Local producer

A service whose `Opening` has a `Producer` owns a `Produce` by value, and `bind_local` gives it a
send-only socket: a datagram for its port is dropped before any block is taken,
as `NetEvent::SendOnly`. `()` is the service without one, at no cost. The
producer runs in the service's task; a client that is a task of its own has a
socket with lanes, on the same executor.

Each turn the service asks `offer` and makes each offer one `Core::declare`, the
acceptance point: a place and no block, the offer's tag kept in it, the work's
one record; the producer keeps a count of open works and nothing else of them.
A refusal is the offer's one answer, `refused`; a declared work has one outcome,
`ended`. A work its port takes ends `Accepted` within its publication, before
the next frame is tried; every other end comes, with its tag, from the core's
ended chain at the next delivery. Once publishing takes the
work and the port gives it a slot, the core writes the Ethernet and IPv4 headers,
the producer's `fill` writes the data in the slot itself, and the core sums the
UDP checksum over it there. Generated data so needs no copy at all.

Progress within one turn is bounded by eight offers and the hold rules. A final
refusal (`TooLong`, `NoRoute`, `Stale`) moves on to the next offer in the same
turn, with no wake. `NoPlace`, `NeighborsFull` and `NoAddress` hold the
producer's offers, the hold belonging to the refused offer: it lasts until one
of the producer's places frees, or the core's `neighbors_changed` counter moves
(an ARP answer or expiry, a resolution given up, every end of work that held a
neighbor), or its `address_version` moves (a lease, its end), or until it is
stale: the source's generation moved, or `current(tag)` is false. A stale hold
gives way to a new offer, which meets `NoPlace` again while the places are taken.
At most eight declared works are open at once. A waiting service registers its
producer for what it can act on: `Interest::Offers` when it would ask at its next
turn, `Interest::Changes` while a hold or that budget stops it, so new data alone
wakes it only when it can declare it; what frees a hold or the budget comes in a
turn of its own.

A source that overwrites what open tags name moves its generation, and the next
turn withdraws each declared work no longer current: it ends `Declined`, with no
slot and no port. Every fill checks `current(tag)` first, so no frame carries a
later generation's data under an earlier work. A declining fill ends its work
`Declined`, moves the next socket's turn past the producer's, and keeps the
producer's flow out of the rest of the turn: one declining fill a turn, and
another socket's work goes. An `Unknown` work is never declared again.

Outcomes reach their clients before the turn ends, on every exit: the delivery
is the turn's last step that can learn a result, after the eviction of memory
pressure too. `end` ends
each open work `Retired`, tells the producer
and only then sets the `LocalEnd` flag the image lent. The producer stays, without a socket:
`bind_local` gives it one for the next run, and takes the flag back. Dropping the service drops
the producer, calls nothing, and its guard sets the flag: every outcome was
delivered before the last await, so every work still open never went out.

## The interface's address

`Service::watch` takes a `ConfigurationWatch` and gives its reader, a `Watch`. The service
says the core's `Configuration` there at once, then at the end of each turn in which
`configuration_changes` moved. `read` gives the last one said; `changed` waits for the
next, the first among them. The network's end says `None`, as the lease goes with it, and the same `Watch` hears
the next run's. A dropped service says `None` for good. A cancelled `run`
says nothing. A service has one watch, and another ends the one before.

The sink lent to `run` hears the core's drops and the service's `ServiceEvent`s:
each turn's beginning, each request it takes by kind, each received frame it takes
in, each socket whose lane still holds requests once the turn took its budget of
them, a full intake, each frame that is written, how
publishing ended, what was free when the turn ended, and whether the pass after it
yielded or waited. The sink counts; the service keeps nothing and reads no clock for
it. A disabled sink, `()` among them, hears nothing and builds no event.

## The end of a network

`Service::run` ends at the first look after a stop, and for nothing else. A stop ends nothing: the
next `run` goes on where this one was.

`Service::end` ends what is open, in its place, and leaves what a first run begins from. It waits for
no application and moves nothing: pool, table, seats and lanes stay where they lie. Every result that
the service knows goes to its place first, and only then does the end show:

| Has | At the end | Comes back |
| --- | --- | --- |
| a socket, an observer | `SocketClosed`; `Outcome::Retired` for what was not decided, the service's unseen commands among it | its lanes by `take_lanes`, when both let go |
| a seat with a connection | the connection's end, then `Gone` | the seat by `take_seat`, when it is dropped |
| a listener | ends | `listen` again |
| a block, a lent buffer in hands | nothing | by itself |
| a leased address; the DHCP server's leases | gone; kept | the next run asks anew |
| the local producer | its works end, `LocalEnd` rings | `bind_local` again |

An application may let go before the end or after it, in any order. `take_lanes` and `take_seat` hear
of a drop by themselves, so no run is needed between. `Service::rests` waits until all of it is back:
every block and loan that they had is home, every socket's lanes and every seat free. It is for who begins the next run
with nothing left of the last; a start that does not wait finds a place that is still held refused
(`OpenRefused::NoSocket`).

A port that copies received frames into the network's blocks has some of them, and keeps them over an
end: the next run over the same live port copies as the first did, and `rests` does not wait for
them. `Service::recall` is for who takes the port down: it gives the port no more and waits until all
came home.

Dropping a `Socket` is an abort, without waiting. It lets go what it holds ahead and what lies in
the lanes that it receives on, and tells the service, which
ends the commands it had not seen `Outcome::Closed` and closes the socket in the
core; observers still read their results.

## Diagnostics

An `Opening` gives the service an image's `Diagnostics`, the
one exception to zero-cost instrumentation (docs/architecture.md,
"Switchable network-core diagnostics"); `()`, the default, is none, and its
points leave no code. Each turn, and each pass of the wait that takes
returns, asks `Diagnostics::on` once. While on, the turn counts into its own
`Diagnosis` on the task's stack, reads the diagnostics' clock at its start
and at each stage's end, and hands the whole count to `Diagnostics::add` at
its end; the core counts its own steps into it through `Count`
(oer-protocols-network-core). Nothing the service or the core
decides reads a count, so the same events decide the same with them on or
off; a switch takes effect at the next turn. These are the counters, and
only these:

| Counter | Counted where |
| --- | --- |
| `turns` | each turn counted, the stages' time is theirs |
| `walked` | each running place a walk of the sockets' running chains visits, ready or not (`Core::demands`); a turn whose core is idle walks nothing |
| `told` | each end that `Core::next_end` tells, the sockets' in the delivery and the producer's: what the port took is not among them, for its end came with its frame |
| `return_batches`, `blocks_returned`, `credits_restored` | each return batch that took something (`returns_of`, in a turn or a pass of the wait), the blocks it brought home and the receive loans it gave back to the pool's account |
| `no_credit`, `no_credit_loans` | each `NotLent::NoCredit` refusal in `NetworkOwner::take_frame`, and the loans out of the account at the refusal |
| `materialised` | each frame `NetworkOwner::publish` wrote whole in the port's slot, whatever the port answers |
| `stage_ticks` | the clock between stage ends, as spans of its own unit (`Ticks`): `Intake` (link, tick, commands), `Returns` (returns, blocks given), `Receive`, `Publish` (offers, frames), `Settle` (eviction, delivery, the turn's end), and `Waiting`, a pass's return servicing |

Off, a turn reads no clock and updates no counter. What it still costs is
the enable check, one `Diagnostics::on` call per turn and per pass that
takes returns (`Counters`': a load and a compare; an image with `()` pays
nothing), and
at each point above a test of that answer, held in the turn's tally: six
stage ends, one per return batch
and per received frame, and in the core one per running place a walk
visits, per end told, per frame built and per refusal for credit. The
turn's tally stays on the task's stack either way.

`Counters` is the implementation for a reader on the service's executor. Its `split`
gives the service's end, with the clock the image chooses (a `ReadingClock`), and a `CountsReader`:
`switch` turns the counting on and off, and `take` gives what was counted since it was
last taken. The service hands a turn's count over before another task runs, so a taking
has whole turns only, and it waits for nothing, a service with nothing to do included.
