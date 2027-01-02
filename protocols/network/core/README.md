# oer-protocols-network-core

A sans-IO network core with one owner: IPv4, ARP, UDP, TCP,
a DHCPv4 client or server, the lookup of names and ICMP echo replies over one Ethernet interface. It takes frames, commands and the current time as values and gives
work back as values. It awaits nothing, holds no waker and places no memory.

The core takes values and gives values. Work is chosen before it exists:
`demands` lists what is ready, with its peer, flow and priority, without building
a frame. `idle` says, with no walk of the running chains, that the list is
certainly empty: no ARP reply, echo reply or DHCP message of the client's or the
server's owed, no question of a name, no connection that has something to send, no running chain
with a head, and no neighbor entry owing a request (a look at each of the
table's entries); `false` says only that work may be ready. A `Grant` chooses one piece, named by a serial that never returns and
by the station address it was chosen for, so an old grant sends neither later
work nor work to another address. `NetworkOwner` alone holds the core, the pool
and the port, and its `publish` writes the frame in the buffer that the port lends and commits
it in one call. No frame leaves unknown to the
core, and the core has no state for work at the port. A datagram's outcome means
accepted by the port, not delivered: until then its block stays with the core,
and a port without a buffer moves nothing. The port lends its buffer for the call alone, and the
owner answers it there, so nothing of a buffer is the network's behind it. A frame that its buffer
does not hold ends its datagram `Outcome::Rejected`, and a producer's declined work ends
`Outcome::Declined`; the buffer goes back unused either way. With each frame that is written the port
is told whether more waits that the same buffer could have held.

**A port that cannot lend copies into a block of the network's** (`give_places`, `input_block`). The
packet lies there from the first octet on, and a datagram's block goes to its socket as it is, with
its data where they lie; it counts toward the socket's group from then on. For any other frame the
block goes home. The port has the block's place alone (`Away`), without its way home, so it may copy on another
level; whoever drops one loses it to the pool. The right to give blocks (`CopyPlaces`) is made of the interface's MTU, so each
holds a whole packet, and the pool's last one is never given. They stay the port's over a run's
end, counted apart (`Pool::at_port`), and come home before the port is taken down (`Service::recall`).

**What waits ends.** A datagram and an echo reply have an age, a policy value of the interface's
(`Age`, given with it and without a default), from their acceptance on. One for a neighbor that
sleeps waits as long as that besides, for it can go once the neighbor has woken: the port says how long
(`FramePort::sleeps`), and is asked once an age is over. Behind it the work ends `Outcome::Expired`, or the reply is dropped
(`IcmpDrop::Expired`), whatever it waited for: a link that is down, a priority that admission control
never opens, a queue ahead. `poll_deadline` names the first of these times. A connection's bytes have
no age, since their bound is the connection's own (`user_timeout`).

**The port chooses who goes next, and the core what goes.** `raise` tells the port of every work that
may go, by the station it goes to and the priority that the port gives its DSCP, and hears whether
there is a way: a work for a station that no link reaches ends at once (`Outcome::Unreachable`), and
one whose interface has its one link down waits. The port keeps what it hears, so a datagram is told once,
as the core takes it (`tell`), and `raise` tells of each source's first at a turn; of every one
(`Tells::All`) where many change at once: a neighbor was written, a link of the port came or went
(`LinkSnapshot::changes`), or a buffer went back without its frame. A buffer comes with whom it is for (`Asked`: one
station, the groups or everyone, and some priorities), and gets the first of `demands` that belongs
there, or goes back unused. The table of the links is the port's, so the core has no size for it.
 Every end at
publication, a frame written or one that fits no buffer, passes the turn to the next
socket.

## Materialising the chosen work

A frame is built only for the work chosen, in the port's slot, in one call
(`NetworkOwner::publish`). The grant carries what its demand already
checked, with the conditions under which it holds, so the frame does not
check it again while they hold:

| Carried | Holds while | Otherwise |
| --- | --- | --- |
| the next hop's station address (datagrams, echo replies) | no known neighbor entry was written or replaced since (the table counts each such change; the count never comes back to a value it had, and once it reaches its end nothing found holds) and the entry's expiry is still ahead | the table is asked again; another station, or none, is `Unsent::Stale` |
| the work's place and serial, the station address it was chosen for | the place still runs that serial | `Unsent::Stale` |

What the work is (its socket, its remote, its data) is read from its place
at the frame, and the address it goes from from the interface at that time,
as before; the DHCP client's messages and ARP frames are checked anew, as
control work is rare. A frame's headers are written into the slot first.
A stored datagram's data is then copied from its block into the slot and
summed with it (`Checksum::copied`): the block's aligned words, all but at
most three octets at each edge, are read once for their copy and their sum
together, stored as whole words where block and slot lie at one offset in
their words, as a block's first octet and a frame's text do (`Placed`), and the edge octets are copied and summed apart; a producer's data is written by the producer into the slot
itself and summed there. The UDP checksum goes into the headers last. No
owner changes: the block stays the core's until the port's answer, and the
slot stays the port's.

## Counting the core's steps

`demands`, `next_end`, `publish` and `take_frame` take a `Count`, which
hears the running places a readiness walk visits, each end told, each frame
built whole in the port's slot and each lending refusal for want of credit
with the loans then out: the core's part of the service's switchable
diagnostics (the runtime's README, "Diagnostics"). `()` counts nothing and
leaves no code; an enabled count is asked `Count::on` at each point, and
only counts. The core reads no clock for it, and nothing it decides reads a
count.

## Work records

Each work of a socket has one record, its command place: the data source (a
block, or a producer's declared length), the generation (the command's
serial, which never returns), the state (free, sending, declared,
ended) and what named the work as it was accepted (`Whose`): a socket's datagram the credit of its `send`, a declared
work its producer's tag (`T`, `()` for a core without a producer). Nothing else in the core, or in a producer, holds the
work. Each place that was used is on exactly one of three chains, as it is free, running or ended and not yet told. The
chain follows the state, and only a state transition moves it, so readiness, ends and free places are found
without walking every place:

| Transition | Chain change |
| --- | --- |
| `send` or `declare` accepts work | free (or a never-used place) → running, at its tail |
| commit of a datagram whose frame was written | running → free: its end, `Accepted`, comes back from `publish` with what named it (`Transmitted::ended`) |
| reject, decline, withdraw, eviction, close, `Unreachable`, `Readdressed`, `Expired` | running → ended, at its tail |
| `next_end` tells an end | ended → free: its outcome comes back once, with what named it |
| `ends` | running → ended, as `Retired`; `begins` lets go what was not told |

A close is no work and has no place: `next_end` tells it behind every end of its socket's works, once.

So a place is never on two chains, and an end is told once: only a running
work goes to the ended chain. A chain holds places, not owners. `demands`, the
neighbors a work protects, `queued` and eviction walk the running chain,
oldest acceptance first. That is the order `demands` enumerates a socket's
work in, subject to readiness and policy: it is no send order. A datagram
whose neighbor is not yet known is not ready, so a later one that is ready
goes before it, and publishing takes what is ready. `next_end(&ends)` tells a socket's ends, oldest first, and its close last. A place is free once its end was told, so
nobody holds a right to a result, and a socket whose ends are not all told is not opened anew. `SocketId::ends` gives the
socket's `Ends`, which outlive its close. A socket opened again in the same core slot has another serial, so an
earlier socket's `Ends` tells none of its ends.

**A running work is on its neighbor's chain too**: those of its socket that go through the same entry of the neighbor
table, and the broadcasts on one of their own. A work protects its neighbor's entry, so the entry's index names the
chain for as long as anything is on it, and each socket has a place for the first of every entry. So a port with a link
for each station, an access point's, is served without a walk past the others: behind a datagram that went to a station
comes the next one on that chain, whatever lies between them in the order of acceptance, and only a buffer for another station
looks its entry up. **The port is told how many wait for that station** (`More`), which is the difference of two numbers on the
chain and is kept nowhere; one that ended amid the chain is counted until the first is past it. A station that is known by several
addresses has a chain for each, and they go one behind the other.

**Headers are remembered by the remote**, as many as there are neighbors, each in the place of its address's last bits. A
datagram to a remote that is not there, or whose headers hold no more, is made as the first was and takes the place:
nothing is refused for want of one. They hold while our address and the neighbor table are as they were.

**Who goes next is asked of those who have something.** The walk of `demands` asks once whether any control work may be
there, and begins at the datagrams where there is none: a run of them has none before each of its frames. A socket has
work if its running chain has a head. A connection has a note (`tcp/noted.rs`), and the table their number: its places
are changed through a guard alone, and as that ends the place is asked and both follow, so nobody writes a note. It says
that something is there: a number that never went or was lost, an acknowledgement or a question owed, a timer that sends
again. Whether it may go is asked where the segment is cut. In the core's tests each step compares the walk with one of
every source, which reads no note.

A local producer's work is declared, not sent: `declare` takes a command place
with `send`'s refusals and no block, keeps the producer's tag in it and returns
the work's `WorkId`, and `open_local` gives the producer a send-only socket, whose port's datagrams are dropped before any block
(`NetEvent::SendOnly`). Its frame's headers go into the port's slot first, then
`publish`'s `produce` fills the data there, given the tag from the place, and
the UDP checksum, summed over that data in the slot, goes last. A frame the port
took with its data written ends its declared work `Accepted` in that call:
`Transmitted::ended` gives the work and its tag, the place is free, and no end
of it is told later; the frame's own life after the port is the port's. A producer that declines
(`Declined`) ends the work `Outcome::Declined`, which also passes the turn to
the next socket, and `withdraw_declared` ends every work whose tag the producer
no longer keeps so before any port saw it. A declared work is never queued
for eviction: it holds no block. `neighbors_changed` counts whatever may have
freed a neighbor entry for a new send: an ARP answer, an entry asked again past
its life, a resolution given up or refused, and every end of work that held a
neighbor, so a waiter for `NeighborsFull` keeps the value it saw.

`tick` comes first at every time `poll_deadline` names and at any later `now`
before work is asked for: an address past its life is no work until then.

## Addressing

An interface's address is its owner's (`Interface::new`) or leased by the
core's DHCP client (`Interface::dhcp`, RFC 2131), whose seed the image draws
from its entropy. The address (`Ipv4`), the link's MTU (`Mtu`) and one over which a
server's every reply is whole (`ServingMtu`) are checked where they are made, a
constant of the composition's when it is built, so no interface is refused. The core alone holds the address, its version and the
client; `configuration` is a snapshot of them, and `configuration_changes`
moves whenever it may have changed. Any change of address, prefix or gateway
moves `address_version`: every datagram and echo reply accepted under the
old one ends `Outcome::Readdressed` with its block home, and neighbors and
owed ARP replies are forgotten, as they were the old network's. Sockets stay
open: they hold a port on the interface, not an address. A send without an
address is refused `SendRefusal::NoAddress` until the version moves.

The client's messages are the core's own control work: no socket, block or
command place. A message is owed while the link is up (`link`, which the
owner reads from its port each turn), and built in the port's slot when it is
chosen. It is sent when the port takes it: its retransmission time starts
then, it counts toward its phase's backoff and tries, and a lease counts
from its transaction's first REQUEST the port took. A message the port
refuses for good, or one whose server's neighbor never answers, was not
sent: it counts neither as a try nor as a lease's start, and its next
attempt waits for the phase's present time. A first DISCOVER is repeated after 250 ms, doubling to
10 s in one transaction: a first DISCOVER can reach the access point before
its port opens (up to 119 ms after the handshake's last message, seen on the
stand), and a lost one then cost 10 s; each wait is jittered down by up to a
quarter. A REQUEST to
an OFFER is repeated after 5 s, doubling every two, five in all, then
discovery starts over. At T1 the client renews by unicast to the server
identifier, at T2 it rebinds by broadcast, each after half the time left and
no less than 60 s, and at the lease's end the address goes. T1 < T2 < the
lease always holds: the server's when so ordered, else T2 three quarters of
the way from a lone T1, T1 half the lease or half a lone T2 when T2 comes
first, else half and seven eighths. An ACK whose lease, counted from its
REQUEST, is already over is dropped (`LeaseFault::Expired`), and no send
or frame uses an address past its lease's end, before any tick too. A NAK starts
discovery over. A link that comes back at a new epoch runs INIT-REBOOT with a
lease: its broadcast REQUEST names the held address with no server
identifier at once, and three times in all on the DISCOVER's schedule, as a
rejoin's first message meets the same race with the access point's key as a
first join's. Unanswered for 1.3 to 1.75 s, the client discovers anew
(`DhcpState::Reselecting`): the link may be another network's, whose server
has no record of this client and stays silent (RFC 2131, 4.3.2), or its own
server is away. Its DISCOVER names the held address as the wanted one, and
**the address stays in use, for configuration and data, until another is
granted**, a NAK or the lease's end (3.7): a server that comes back gives the
same one, and no connection ends for its silence. No repeat extends the lease.
A NAK takes the address away and starts discovery over;
at the lease's end the address goes. Without a lease, a new link
starts discovery over at once.

A link at a new epoch may be another network's, where the same address is
another station's, the router's first of all. So every known neighbor is past
its life there, and an ARP reply owed to the link before is dropped. A datagram
or a connection that needs a neighbor asks once more, from the first request
on, and ends as ever if nobody answers: one exchange a link is the price.

An access point may not let a station's data pass in the first moment of a link,
and the station cannot see that. So a question that first goes within 250 ms of
a link, and has no answer, is repeated once after 250 ms. That one is beside the
three, and the others follow a second apart.

The client has no address conflict detection: an offered address is bound
on its ACK without an ARP probe (RFC 2131, 2.2 and 4.4.1; RFC 5227), and no
DECLINE is sent. A reply that returns another client's identifier is dropped
(`DhcpDrop::Identifier`, RFC 6842, 3); one that returns none is taken, as
RFC 2131's servers return none. While a client runs, data and echo replies
protect at most all neighbor entries but one, so a renewal always finds one: a send that would
protect an entry data does not protect yet costs a place, cached or not. Messages the client does not
take are counted (`NetEvent::Dhcp`) and change nothing.

## Serving addresses

An interface whose address its owner gives may serve DHCP beside it
(`Interface::serving`, RFC 2131, 4.3). The server is a parameter of the core,
`S`: `NoServer`, the default, has no value, so a core without a server holds
nothing of one. A client is never beside it: they are two variants of the
interface's address. One core serves one interface; a board with a station and
an access point has two cores, of one type if `S` is the same, so their code is
in the image once.

The server's memory is its composition's, `LeaseTable`: about 300 octets an
address, as a client's identifier is kept whole (up to 255 octets), and 1 300
beside them. A place's index is its address, so no address has two clients.
What holds it is one of four:

| State | Holds until | Then |
| --- | --- | --- |
| `Free` | | |
| `Offered` | its offer's time, which begins when the OFFER is owed | free |
| `Bound` | the lease's end, and `kept` after it | still its client's previous address (4.3.1); another client gets it last, the one that ended first before the others |
| `Declined` | its rest's time: a client or a probe found the address in use | free |

Each message reads the table at its own time; only a probe's wait has a timer. The range, the
router, the domain name servers and the four times are given values; `Terms`
checks them once, at compile time where they are constants. Nothing the radio knows reaches the server: a
client that leaves loses no lease. An end leaves the leases
as they are, and the next run goes on with them.

- **An address new to its client is asked for on the link first** (2.2 and
  3.1 (2), a SHOULD): one ARP request, and the OFFER follows when nobody
  answered within the time the composition gives (`Probe::Wait`), counted from
  the port's taking the request. An address somebody answers for rests, is told
  (`ServerEvent::InUse`), and the client is offered another, probed too. The
  client's own answer keeps nothing from it. A client with a record never waits:
  its offer, its lease and its previous address are offered at once, and a
  REQUEST has nothing checked (3.1 (4), 3.2 (2)). Eight are probed at a time.
  `Probe::Never` offers at once, which the clause lets an administrator choose.
- A DISCOVER takes an offer and never a lease. A bound client is offered what
  it has, for the time left (4.3.1).
- A REQUEST that names this server, by its identifier or by unicast, is granted
  when the address is the client's own or free, else refused.
- A REQUEST to every server is answered from the client's record. Without one
  the answer is the composition's `Link`, asked in one place
  (`LeaseTable::without_record`). `OthersMayServe`, the default, stays silent,
  as 4.3.2 has it. `WeAloneServe` restores a record whose address is free here
  and refuses any other: a departure from that clause, whose reason is other
  servers.
- A lease is bound when its REQUEST is read, not when its ACK goes: a lost ACK
  costs a repeated REQUEST, which is answered alike.
- A reply goes by 4.1: to the station in 'chaddr', or to all when the client
  asks for that or has none. It asks no ARP and writes no neighbor entry. It
  returns the client's identifier (RFC 6842, 3). It fits the datagram of 576
  octets every client takes, so no option is ever left out.
- A place owes one reply, the last its client asked for, eight in all; a client
  without a place gets its NAK or its INFORM's answer one at a time. A reply
  past these bounds, or one that fits no buffer of the port, is not sent, and the
  client asks again (4.1).

What the core does not take or do is told once, `NetEvent::Leasing`: an address
declined, none left, no record, a message it does not read. It serves its own
link: a relayed message is dropped, and so is one with options overloaded into
'sname' and 'file' or an identifier in pieces, which the codec does not join.

Three bounds of what it promises:

- After a reboot the table is empty, and an address may still be used by a
  client that has not asked since. A probe finds it only if it hears the one
  request and answers within the wait: a station asleep for longer, or one the
  broadcast did not reach, is not found. With `Probe::Never` nothing is. Then
  another may be leased the same address; under `OthersMayServe` that lasts
  until the first client's lease ends or it renews by unicast.
- A client's RELEASE that arrives after its own later REQUEST ends the lease
  that REQUEST won: the protocol gives a server nothing to tell them apart. One
  link delivers them in their order.
- A flood of DISCOVERs holds the free addresses until its offers end; leases are
  untouched. A station that completes the exchange under many identities can
  take the range.

## Connections

A core may carry TCP connections (RFC 9293): `Core::with_tcp` is lent their
table, `Connections`. They are a parameter of the core, `X`: `NoTcp`, the default, is
empty, so a core without them holds nothing of TCP.

The composition owns the memory, a `ConnectionStorage`, whose type has every number:
places, blocks, cells and the rest, checked when it is built. It holds nothing (`ConnectionStorage::uninit`, or the boot's
zeroes) until the claim makes each of its parts where it lies, as a pool does with its `BlockStorage`: none is made on a stack
and moved. `claim_with_tcp` gives it
to a brand together with the pool's blocks, by the brand's one right: so a brand has one
table, as it has one pool, through every core that takes them. As `claim`, it gives the pool as
new (`NewPool`): every block is home, so it keeps what the streams need without a
refusal, and its groups are named here once, whose number is checked when it is built. With it
come the table
and `Holds`, the proof of its numbers. The table's type has none of them, so tables of
any sizes share one copy of the code. An image whose networks differ in having TCP
gives them one type too: the one without has the table of `NoConnections`, the least
there is, which takes 896 octets on a 32-bit chip. Nobody listens there, so a
stranger's segment is reset (3.10.7.1). With `NoTcp` there it would have the core and
the service twice.

**A handle is never refused.** `ConnectionId` is no copy, its brand has one table, and an
ended connection keeps its place until `take_end` or `abort` takes the handle, over the
next core too. So it always finds its own place. A table has one place at least
(`oer_portable_values_bounded::Row`), and a read by the handle's index asks for nothing.

An application opens one with `connect`, gives its stream blocks with `write`,
takes the peer's with `read`, and ends its half with `finish`. `write` accepts
or gives the block back. After that a block has no result of its own:
`Progress` says how many octets the peer has, and `End` says it once more with
how the connection ended. That count is certain, and no later failure takes it
back. `abort` ends a connection at once and resets the peer.

### The states

A connection is `Opening` or `Open`; an open one is two halves. RFC 9293's names
are pairs of them:

| Ours | Theirs open | Theirs finished |
| --- | --- | --- |
| sending | ESTABLISHED | CLOSE-WAIT |
| closed first, not acknowledged | FIN-WAIT-1 | CLOSING |
| closed after theirs, not acknowledged | | LAST-ACK |
| closed and acknowledged | FIN-WAIT-2 | it ended |

`Opening` is SYN-SENT, and SYN-RECEIVED once the peer's SYN crossed ours.
TIME-WAIT is no state of a connection: the pair rests in the table, in a record
without a place and without a block. A place is free once its holder took the
end, so nothing late meets a later connection. What came in order before a
peer's close stays to be read until then. A core whose run ends over such a text
says `Retired` and not `Finished`: its holder does not have everything.

An open here never takes a pair that a connection, a handshake or TIME-WAIT has,
nor a port that is listened on: it tries another. Ports are drawn by RFC 6056's Algorithm 3 and first numbers by RFC
6528, both under a `Secret` the image draws at each start.

### Listening

`listen` takes a port, and `accept` gives the connections peers opened to it, the
oldest first. Until then a connection is the listener's: one that ends before is
never told of, and `unlisten` resets the rest.

**A stranger's handshake is a record, no connection** (SYN-RECEIVED of a passive
open). It holds no place, no block and no neighbor: its answer goes to the station
the SYN came from. The segment that ends it brings the connection its place, and
may bring its first text.

- **A place is free for every record.** There are never more records than free
  places, so no peer that ends its handshake is refused, and an open of ours that
  takes a place gives the oldest record away.
- **A SYN past the bound takes the place of its port's oldest record** (RFC 4987,
  3.4). The bound is the free places, and the listener's `waiting`, which counts the
  connections nobody has accepted too. Without a record to take, the SYN is dropped
  and its peer repeats it. Both are told as `NetEvent::OpeningDropped`.
- **A flood reaches the records alone:** no connection, no block, no neighbor's
  entry. One that turns the records over within a round trip keeps new peers out.
- **A pair in TIME-WAIT opens anew** by a SYN past every number the peer used
  (MAY-2), and our own numbers begin past ours. It rests on until the handshake
  ends, as the SYN may be an old one or a stranger's, and answers what is not of the
  handshake: a true peer's FIN that goes again is acknowledged, never reset.
- A SYN with no route back, or whose neighbor could have no entry, is dropped.

### How much memory a connection has

A connection's window has a number of blocks of its own, `WindowBlocks`, up to the
table's `CELLS`: its holder says it with `connect` and `accept`, and
`ListenOptions::window` says it for a connection nobody has accepted yet. `accept`
may make it larger, which the peer hears at once. It is never made smaller, as what
was announced is not taken back (3.8.6, SHLD-14). So a fast download does not make
every other connection as large as itself.

What the connections receive counts toward the streams' group, `Group::streams`,
the one group that may have blocks of its own: `NewPool::keeping` names how many, and no
other group takes one of them, taken or not. A window is a promise to a peer, so the
memory for it must be there whatever the datagrams do. Every other group has a limit
alone, which pins nothing: a datagram without a block is dropped, and nobody was
promised more. The composition keeps as many as its connections' numbers add up to
(the runtime's README, "Streams"); a table on a pool that keeps none shares with the
rest, and a text without a block is then dropped and comes again.

### What goes, and when

A segment is chosen when a port gives it room, and accepted when the port took
it: SND.NXT moves then. An acknowledgement, a RST and a FIN hold no memory: each
is a fact that the next frame says.

- **Handshakes and acknowledgements go with control work,** texts take turns with
  the sockets' datagrams, a segment each.
- **All that one turn reads is one acknowledgement** (MUST-58, MUST-59). A turn of
  the service reads eight frames at most, so a sender hears one for each eight
  segments at least, and one for whatever its window let it send. Past a gap up to
  three of one number go in a turn: three are what a sender without SACK repeats a
  segment on (RFC 5681, 3.2), so it needs no second turn.
- **One timer runs for our half:** for an acknowledgement (RFC 6298), or for a
  window that is closed or too small; before that, for a probe or for a segment that
  is late ("What is lost", below).
- **A refusal of the port for good counts as a loss on the air.**

### What is lost

A segment sent has a record until it is acknowledged: where it ends, when it went,
whether it went before, and how it stands, under way, kept by the peer past a gap, or
lost. What is lost goes again before anything new.

| The peer | How a loss is found | How soon |
| --- | --- | --- |
| permits selective acknowledgements (RFC 2018) | by time (RACK, RFC 8985, 6): a segment went before one that arrived, and is not there a quarter of the least round trip later, or at once with three past the gap | a round trip |
| the same, and nothing behind the lost one arrives | by a probe (TLP, RFC 8985, 7), after two round trips and 200 ms more for a lone segment | three round trips |
| does not permit them | by the third copy of an acknowledgement, and one more for each round trip (RFC 5681, 3.2, RFC 6582) | a round trip |
| any, and no answer comes | by the retransmission timer (RFC 6298) | a second at least |

- **The window comes down by half over a round trip** (PRR, RFC 9937), for both kinds
  of peer: a segment goes for about each two that arrive. A repeat that is lost is a
  loss again. What the timer finds leaves one segment.
- **No peer opens the window by what it repeats:** copies count for no more than was
  under way as the recovery began (RFC 9937, 6.2), a block for what was sent and
  nothing else, and answers to a closed window's probe count for nothing.
- **In a recovery no probe goes** (RFC 8985, 7.2): a repeat that is lost with nothing
  behind it, or its answer, is the timer's to find.
- **We tell a peer what we keep** in every segment while there is a gap, the block of
  what came last first; a text beside them is so much shorter. What was told of is
  kept: it is never dropped for want of memory.
- **What the peer kept is forgotten when the timer runs out** (RFC 2018, 8): it may
  have taken it back.

`SEGMENTS` is how many may be under way at once, a record of 16 octets each. With all
in use nothing new goes, whatever the windows allow. It is at least `BLOCKS`, or the
storage does not build, and that many are enough for a peer whose segments are as large
as a block. One that takes 536 octets a segment has a third of the blocks' octets under
way then.

**An application of small texts loses blocks, not records.** A `write` takes a block
whatever its length: eight blocks are 12 KB of a full stream, and 400 octets in a round
trip of texts of 50 each. `Coalesce::WhileUnanswered` makes one segment of such texts,
and they lie in their blocks as before. An application with many of them gathers them in
a block itself.

Not here:

- a faster growth than Reno's: RFC 9438 (CUBIC). With windows of some hundred segments it grows
  as Reno does, and is some tenth faster on a way that loses;
- the telling of a segment that came twice (RFC 2883). A peer's is read;
- the undoing of a reduction that was for nothing (F-RTO, RFC 5682; Eifel, RFC 4015).

### A word from the way

A router or a host may say by ICMP that a segment of ours did not arrive (RFC 9293,
3.9.2.2). Anyone can write such a message, so it counts only if the number it quotes is
where a segment begins that is not acknowledged: with 16 records, 16 numbers of 2^32,
where RFC 5927, 4.1 asks for any number under way. Every other is counted
(`IcmpDrop::Stray`). Handshakes nobody accepted and pairs at rest hear none.

| The word | An opening | An open connection |
| --- | --- | --- |
| the port or the protocol is not there | it ends `Refused` | remembered |
| any other way of not arriving | remembered (MUST-56) | remembered |
| the packet is too large and may not be cut | nothing | segments become smaller |
| a Source Quench | nothing (MUST-55) | nothing |

**Remembered** says how a silence ends that lasts too long: `Unreachable` and not
`TimedOut`, unless the peer was heard since.

**The segment follows the way's MTU** (RFC 1191), for this connection and its life. All
that went and was larger goes again at once, cut anew: that is no loss, so the window
begins at one segment and slow start brings it back to where it was.

- **A word counts if it says less than is known**, so a burst of them is one step.
- A router that does not say how much its next hop takes means 576 octets. No word makes
  a text smaller than 48 octets.
- **A way that drops large packets and says nothing** is found by the timer: after three
  timeouts, seven seconds, of a segment larger than any that arrived. The next are as
  large as the largest that did, or 536 octets. A way that took a segment of that size
  and is silent is down, and its segments stay as they were.

Not here: a way that becomes narrow after it took full segments, and says nothing: such a
connection ends by its own time. A larger MTU is not looked for again within a
connection, and none is remembered for the next.

### Who may keep a connection waiting

| Who | How long |
| --- | --- |
| a peer that does not answer our open | three minutes (MUST-23): `TimedOut`, or `Unreachable` if the way said so |
| a peer that does not end its own | 63 seconds: the record is forgotten |
| a peer that acknowledges nothing | `user_timeout`: `TimedOut`, or `Unreachable` if the way said so. At the third repeat of a segment `Delivery` says `Delayed` |
| a peer that is silent while nothing of ours waits | for ever, or as `keep_alive` says: `TimedOut` |
| a peer that answers and keeps its window closed | `closed_window`: for ever (MUST-37), or `Stalled` |
| a neighbor that never answers | an opening ends `Unreachable`. An open connection asks again until its own time is over |
| a link that is down, an address that is gone | as a silent peer. Another address ends its connections at once: `AddressLost` (MUST-45) |

A connection keeps its next hop's neighbor entry for its life, and asks for it
only while something waits to go.

### Whether a peer that says nothing lives

A connection that asks for it (`KeepAlive::Asks`) asks its peer once nothing was heard for a time
and nothing of ours waits (RFC 9293, 3.8.4, MUST-26): one segment without text, of a number that the
peer has (SHLD-12). A peer that lives acknowledges it, one that forgot the connection resets it, and
one that is gone is silent. The questions are two at least (MUST-29), and count whether they could
go or not. While something of ours waits, the user timeout bounds the silence instead.

### What the composition says

Nothing here has a default. Beside each value is what a document or Linux 6.12
says of it.

| Value | Said elsewhere |
| --- | --- |
| `TcpTerms`: the delay of an acknowledgement | under 500 ms (MUST-40), or it does not build; Linux 40 ms at least |
| `TcpTerms`: the rest of a pair | four minutes (3.4.2, 3.6.1); Linux 60 s |
| `ConnectionOptions::user_timeout` | 100 s at least (SHLD-11) |
| `ConnectionOptions::closed_window` | for ever (MUST-37) |
| `ConnectionOptions::keep_alive` | off (MUST-25), and two hours at least before the first question (MUST-28); Linux asks again each 75 s, 9 times |
| `ConnectionOptions::coalesce` | on (SHLD-7), and off by choice (MUST-17) |
| `PLACES`, `WAITS`, `LISTENERS` | connections, pairs at rest and ports listened on at once. The answers owed to strangers at once are two, whatever the composition |
| `WindowBlocks`: `connect`, `accept`, `ListenOptions::window` | the blocks of this connection's window, up to `CELLS` |
| `ListenOptions::waiting` | a listener's handshakes and connections nobody accepted yet: nobody says |
| `SEGMENTS` | segments under way at once: `BLOCKS` at least, and more for peers whose segments are smaller than a block |
| `BLOCKS`, `CELLS` | blocks given and not acknowledged, and blocks of the window: "How fast a long way is", below |

What an RFC gives with a clause is a constant at its site: 1 s and 60 s for the
retransmission timeout, ten segments for the first window, 500 ms between two
challenges.

A connection's place takes about 580 octets, a handle for each of its blocks and 16 for
each of its `SEGMENTS`;
a pair at rest takes 32, and a handshake about 150.

### How fast a long way is

**A stream's speed over the Internet is its memory**: no more is under way in a round trip than
the blocks it was given, `BLOCKS` of them where we send and the window where we receive. A program that downloads says
so many for that connection as its way asks for.

Mbit/s of a stream over a line of 60, by the blocks and the round trip, as two cores have it in memory:

| Round trip | 16 | 32 | 48 | 64 | 128 | 256 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 4 ms, a home | 25 | 49 | 53 | 53 | 53 | 53 |
| 20 ms, a server near by | 8 | 16 | 23 | 29 | 45 | 45 |
| 50 ms | 3.5 | 7 | 10 | 13 | 22 | 32 |
| 100 ms, another continent | 2 | 3.5 | 5 | 7 | 11 | 17 |
| the blocks, of 1 536 octets | 24 KB | 48 KB | 72 KB | 96 KB | 192 KB | 384 KB |

A board has the same: with 48 blocks it sent 19.6 Mbit/s over 25 ms and 7.9 over 64, and with a window of 32 it received 14.9 over 25.
Past what the line carries in a round trip more blocks bring nothing.

### What a stranger may do

A segment's numbers are judged first, and nothing changes before its checksum is
right. A RST ends a connection only at the exact next number. Any other in the
window, a SYN, or an acknowledgement older than any window is answered at most
twice a second (RFC 5961). A segment of no connection is reset, to the station it
came from: no neighbor is asked.

### Departures from RFC 9293

Each is signed at its site with its reason.

- Urgent data is read as the rest, and nobody is signalled (MUST-30 to MUST-33).
- A pair rests for as long as the composition says, and a full table gives its
  oldest away (MUST-13).
- A RST does not end that rest (RFC 1337), and an acknowledgement alone is not
  answered there.
- The answer to a SYN is repeated for 63 seconds, not for three minutes
  (MUST-23): its peer repeats its own.
- A segment with a bad option is dropped, and nothing is reset (MUST-7).
- No ICMP message ends an open connection, where SHLD-26 has a hard error do it (RFC
  5927, 5.2).
- A probe's wait for a delayed acknowledgement, 200 ms, and the 300 s a least round
  trip is believed for are numbers RFC 8985 leaves open; they are Linux 6.12's.
- A round trip of a repeated segment says nothing while none is known (RFC 8985, 6.2,
  step 2, has no word for it).
- Neither ECN (SHLD-8) nor timestamps (SHLD-4) are offered.
- The time to live is 64 and no setting (MUST-49).
- There are no source routes (MUST-51 to MUST-53).
- One acknowledgement a turn, where SHLD-19 has one for each second segment.
- A stream begins with ten segments (RFC 6928) and grows by up to four for an
  acknowledgement, where RFC 5681 has three and one. A beginning that lost some is
  followed by careful ones.

### The stores

**What we send** (`SendStore`) is the application's own blocks in the stream's
order, given by value. A segment is cut from them each time it goes, over as
many blocks as it touches, in one read that copies and sums. So a repeat need
not be the segment that was lost. An acknowledgement may end anywhere. A block
goes home when all of it is acknowledged, so a store holds less than one block
beyond the octets it owes.

**What we receive** (`ReceiveStore`) lies in cells of the window, one block
each, from the first octet not handed out. A text is copied to its place in them
and summed in the same read; nothing of it is entered unless the sum is right.
What lies past a gap is an `Island`, four at most, as many as a header tells a
peer of.

- **The memory is the window's length, never the peer's choice:** the blocks up to
  the last octet held, and one more at most. A window in segments of one octet
  takes no more than one in a single segment.
- **Only gaps are written.** A repeat is summed and not written, so a wrong one
  changes no octet that is held.
- **Filling a gap never needs memory:** its cells are there already.
- **A reader gets a block with the text in order.** That is the cell itself, or,
  while an island lies behind the text in the same cell, a copy of the part before
  the gap. The copy needs a free block (`NoBlock`); the text stays until there is
  one or the gap is filled.
- **The announced edge never moves left** (RFC 9293, 3.8.6, SHLD-14), and never
  past what the cells hold. The pool reserves nothing for it: a text that finds no
  block is dropped, and the peer sends it again.

## The addresses of a name

A core may look names up (DNS, RFC 1034 and 1035): `CoreBrand::with_names` lends it the
table of its questions, `Names`, and gives an `Asker` for each of the table's places. It is a
parameter of the core, `N`: `NoNames`, the default, is empty. The table's type does not
say how many places it has, so the networks of an image share one.

**An asker has one question at a time**, and its place is its own: no question is refused, and
none waits for another's. `look_up` takes it, and gives up the one before; `looked` gives its end once:
four `Addresses` at most, in the server's order, and for how long they hold, or `NoAddresses`.

| `NoAddresses` | When |
| --- | --- |
| `NoSuchName`, `NoAddress` | the server says that there is no such name, or that it has no address of this kind |
| `Failed` | servers answered, each with a failure of its own |
| `Silent` | no server answered |
| `TooLong` | the answer was cut short |
| `NoServers` | the interface has its address, and no server |
| `Local` | the name ends in `.local` or `.localhost`, which no server is asked for |
| `Retired` | the network ended |

**It is a stub resolver** (RFC 1123, 6.1.3.1): it asks the servers of the lease to look further, or, where
nobody leases the address, those that the composition gave. Without an address yet the question waits; another
address begins it anew, with the servers of its lease.

**Each server in its turn** has two seconds, then each four, then eight (RFC 1035, 4.2.1). One that answers with a
failure, or cuts its answer short, is asked no more, and the next has its turn at once. So one server that is silent is
given up after 14 seconds, and two after 28. How long a program waits is its own to say: it gives up with `look_no_more`.

**An answer is believed if it has all of its question** (RFC 5452, 9.1): its server's address and port, our address and the
port that it went from, its identifier, its name, type and class. Each time a question goes its port is drawn anew
from 1 024 on, and its identifier, by the `Secret`: who does not see our frames guesses both within the seconds of one try. What
is no answer is told as `NetEvent::Name`, and the question goes on. **Who sees the frames can answer what he likes:** whom
a program talks to is for TLS above to prove.

**An answer may give any host's address**, one of the own network or of the device itself among them, for a home's servers have
such. A program that serves a page on the local net and trusts who comes from there checks the name that the request is
for (`Host`, RFC 9110, 7.2), or a page elsewhere whose name turns to a local address speaks for its reader.

Of the answer's records those alone count that lie on the way from the name, over eight aliases at most, whatever order they
have. A core asks that an answer has 1 232 octets at most (RFC 6891), for it puts no fragments together.

Two departures, each marked at the top of `dns.rs`: nothing is kept of an answer or a failure (RFC 1123, 6.1.3.3), and no
question goes over TCP (RFC 7766, 5). A third is at the first of the times.

## Groups of hosts

**Anybody sends to a group** (RFC 1112, 2): a datagram to 224.0.0.0 to 239.255.255.255 goes at once, as a broadcast does,
to the station address that the group has, 01-00-5E and the last 23 bits (6.4). No neighbor is asked for and nobody joins
for it. It lives for one network (6.1), or as long as its socket says with `to_groups_within`. What goes to one host or to
everybody has 64, or what `to_hosts_within` says (RFC 1122, 4.1.4).

**A socket hears the groups that it joined**, on its own port: `join_group`, `leave_group`. Whether a core's sockets may is a
parameter of it, `G`: `NoGroups`, the default, has none of the code for it, and `CoreBrand::with_groups` lends it the places
for its `Memberships`, one for each socket in each group. A close leaves all, and so does the network's end.

A frame to a group of stations is taken where somebody hears a group of that station address, and it has a datagram to a
group of hosts (RFC 1122, 3.3.6). 32 groups share each station address, so the datagram says which it is. One that came to
our station alone counts too: an access point may send a group's frames so, to each of its own. What is to a group is
never an answer to DHCP or to a question of names, and an echo request to one is not answered (RFC 1122, 3.2.2.6, leaves that open).

**A datagram says to whom it came** (RFC 1122, 4.1.3.5), in a group or not: `SentTo` is us, everybody, or a group by its name.

One departure, at `Core::send`: what goes to a group never comes back to its own host (RFC 1112, 6.2).

### What the routers are told

An access point or a switch that looks who is in a group sends its datagrams nowhere else, but for those to 224.0.0.0/24 (RFC
4541, 2.1.2), and a router sends none at all. So where a core hears groups it tells of them by IGMPv3 (RFC 9776), and to a router of version 2 in
the words of that (RFC 2236). Each message lives for one network, has the option by which routers look at it, and goes as
control work, before the datagrams.

| What happens | What goes |
| --- | --- |
| the first socket joins a group, or the last leaves it | that it did, at once, and once more within a second by chance |
| a router asks | one answer with each group that it asked for, by chance within the time that it gives, and never at once |
| it asks again before that | the answer waits no longer for it, and may go sooner |
| the link comes up at another epoch | every group that is heard, as if it was joined: the routers may be others |
| a router of version 2 asked | a message for each group, until none was heard for 250 seconds and ten times what the last one gave. A leave is told once |

Of 224.0.0.1 nothing is told. Without an address nothing goes, and what is owed waits for one. A query without the routers'
option, one for every group that is to another than 224.0.0.1, and one of version 1 are not read: `NetEvent::Query` tells of them. Whatever a stranger asks, one answer waits, so
it has a message of ours for a query at the most, and ten or so a second.

Two departures, each marked at the top of `groups.rs`: a router of version 1 is not answered, and another host's word of a
group does not keep ours back.

## Answering echoes

An echo request for the interface's own address owes a reply from that
address with all its data (RFC 792, RFC 1122, 3.2.2.6): its ICMP message is
copied into a block, never the pool's last free one, at most `ECHOES` owed
and `ECHO_RATE` accepted a second. A reply waits for its neighbor as a
datagram does, and ends with its block home when the port takes it or
refuses it for good, its neighbor never answers, the address changes or the
core's run ends; each end that freed its neighbor moves `neighbors_changed`. The
infinite lease of RFC 2131, 3.3 is kept as its value, some 136 years, not as
a lease without end. Everything
else (broadcast echoes, other types, malformed, too long, over a bound) is
counted (`NetEvent::Icmp`) and never answered.

### A word about a datagram

A host or a router may say by ICMP that a datagram of ours did not arrive. The socket that
sent it hears so (RFC 1122, 4.1.3.3): `receive` gives an `Arrival`, a datagram or an
`Undelivered`, which names where it was sent and one of three words.

| The message | The word |
|---|---|
| Destination Unreachable, port (3) or protocol (2) | `PortUnreachable` |
| fragmentation needed (4) | `TooLarge`, the most data the way takes: the MTU less 28 octets, never below 40. A router that names none means 576 (RFC 1191, 3 and 5). `Unreachable` if the datagram was no larger |
| any other of these, Time Exceeded, Parameter Problem | `Unreachable`: lost on the way, and no proof that the next will be |
| Source Quench | none (RFC 6633, 5) |

It is the socket's if the message quotes a datagram from our address and the socket's port,
to one host. Every other is `IcmpDrop::Stray`. That is all that is checked: the core
keeps no list of what it sent, so a word is a hint. The core changes nothing by it, and the
application compares it with whom it asked (RFC 8085, 5.2). A way that drops ICMP says nothing.

A word waits in the socket's receive queue and takes no block. It is laid only where another
place stays free beside it, or into an empty queue, so the last place is a datagram's; one that
finds none is counted (`NetEvent::ReceiveFull`). One equal to a word that waits is not laid
twice. A local producer's socket has no receiver: its word is asked for (`next_undelivered`).

A brand's one right (`NetworkClaim`, neither `Copy` nor `Clone`) comes from one of two
places. `with_local_network` gives a scope one, whose brand lives as long as the scope: a
test's. An image's storage lies in statics, so its networks' brands have names,
`ImageNetwork<N>`, where `N` is the right of the program's own that the network was given
([the placement](../../../portable/memory/placement/src/right.rs)): there is one of each, and
`NetworkClaim::of` uses it up. `claim` takes the brand's right and
cannot refuse: it gives one pool and the right to one core, and `claim_with_tcp` one
table of connections too. Blocks are values lent
from that pool, and they and every handle carry the brand, invariantly, so another
network's value does not compile. The pool's storage (`BlockStorage`) holds nothing until the pool
makes each block in its place, so it costs neither the flash nor a stack.

**A block goes home when it is let go**, by its destructor: its place goes on a chain in the same
storage, by the link that it has, and a bell rings. The pool takes what came at its next look
(`Pool::take_home`, and before it says that it has none), and only then does the block stop
counting toward its group: a destructor enters no account. `Pool::give` is that look right after
the drop. A receive loan goes home the same way. So a block is of its pool's executor, and does not
leave it.

A socket has `CREDITS` command places and a place of its own for its
close. A place frees when its command finished and its result was read or its
observer dropped; a dropped observer alone frees nothing, so a late end never
reaches a later command.

An ARP probe for this address, whose sender is 0.0.0.0 (RFC 5227, 2.1.1), is
answered and enters nothing in the neighbor table.

A datagram waiting for its neighbor holds a block, never a port slot. An
accepted datagram's neighbor keeps its entry: no datagram asks another's neighbor
away, and past the table's size `send` refuses with `NeighborsFull`. Its station
address is read when the frame is built, so a change reaches a datagram that
waits, and a grant chosen for the old address goes stale. A neighbor that expired
is asked again, and one that does not answer ends the datagram with
`Outcome::Unreachable`.

`NetworkOwner::ends` ends what is open, and `NetworkOwner::begins` leaves what a new core is, in the
same place; a test compares the two. Between the two the owner of the core tells every end: a datagram
that still ran ended `Outcome::Retired`, a connection `Ending::Retired`, each told by `next_end` as any. The core's blocks are in the pool then. Those that
applications hold stay out (`Pool::outstanding`) and return later. Serials go on across the runs,
so an old handle finds nothing.
