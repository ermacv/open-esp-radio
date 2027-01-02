# IEEE 802.11 data plane

`oer-protocols-ieee80211-core-datapath` is a sans-IO core. It forbids unsafe
code, has no runtime panic path and touches no port, frame buffer or clock of
its own: every instant and every arena is its caller's. It holds today:

- `engine`: an installation's engine: the radio, once, and its parts, an interface each
  (`Part`): of a station (`EngineOfStation`), of an access point (`EngineOfAccessPoint`), or of
  both beside each other (`EngineOfBoth`; **Two interfaces**, below). An access point's group
  is beside its part (`GroupPeer`; **An access point's group**, below). The radio's are the queues of all peers with the accounts of the air,
  the gate, the receive round with what waits for the network, the turn's budget and the
  buffers that are out. A part has all that has its role: its peers and
  their links with a rate controller in each, its BSS, keys, groups, agreements and rule. The radio asks a part by one list
  of questions (`engine/part.rs`), and nothing else crosses. It runs over the port, the network's end
  (`Network`) and the controller's end
  (`Told`): its transmit half and its receive half (below). These, with the events' sink and
  the source of the backoff draws, are its surrounding, one parameter of every section
  (`Surrounds`): a tuple of the four is one, and a composition names it once, in its alias of
  `Turn`. It is made
  once where it stays (`Engine::place`, of its interface's
  rights and the installation's gate; **Where it lies**, below) and holds every place for the installation's life: the
  data plane, the gate's place, the key places, the
  group places, the agreements' places and the rule's. The frames lie in
  the port's book (`EngineTx`), each with the engine's record (`Frame`).
  Its state is a sum: the data of the whole engine rests, flows or is stopped, and a peer is free
  or linked with its link. An interface has no such state: it begins by its controller's `Start`
  or `Link` and ends by its `Stop`, while the other's data flows on. A
  controller acts through views of these places (`EngineData`, `PeerPlace`,
  and on a linked peer `KeyPlace`), whose handles
  offer only the transitions their variant admits. The gate's view is the
  contract's (`GateNow`): `FlowingData::gate` lends it with the port to what
  the controller does under it (an opening, the closing's begin, a retune's
  request) and then makes the intake's pass itself. `RestedData::flows`
  starts the data by the proof that the radio runs, and `Engine::interface` lends an interface's
  while it flows; `FlowingEngine::stop` answers at once: every link ends,
  what waits in the port is withdrawn, the buffers lent are
  disowned, what the reorder retains goes back, the data's key ends
  (no end is told: the stop is the end of the run's keys, a write that
  waited is dropped, and the port's key stays installed until the rest),
  and a chain on the air settles as it ends, its frames leaving without a lesson. While the
  radio lives the engine takes what the port raises, whether its data flows or not: what lands for
  stopped data goes back, counted. `StoppedData::rest`
  rests every place of the engine at the radio's stop, by its `Stopped`, lent: each
  chain the stop ended is settled, its frames lost with their fate
  unknown (`DataLoss::Indeterminate`), and every frame left is withdrawn
  (`DataLoss::LeftBehind`); the gate rests shut. The gate is the contract's
  place (`TransmitGate`: shut, open, closing), its closing the one
  operation that is polled; every write of a slot answers at once. One
  code serves both roles: where they differ, in whom an MSDU goes to and whose
  frames are heard, it asks the interface's role
  (`InterfaceRole::ROLE`). Every peer has a pairwise key's place (`keys`),
  the contract's `KeyPlace`: an empty one keeps the key that waits to be
  installed, an installed one the key's transmit numbers and receive frontiers
  and whether it leaves. **A peer's key is written while no chain laid for that
  peer is on the air**; a write that waits holds that peer's data and nobody
  else's. A key goes into an empty place alone (`EmptyKey::install`), and an
  installed one is removed (`InstalledKey::remove`) or gives its place to
  another (`InstalledKey::renew`: the removal, the reading of what the ring
  held of it, and the installation). A removal ends the peer's receive
  agreements and gives back what they retain, each unit counted (`EarlierKey`; at a link's end
  `NoLink`), since our MAC acknowledged it; a renewal keeps them (**A key put
  in the place of the link's**, below). A key that waits says so
  (`KeyPlace::Writing`), and the memory it crossed in comes back with the end of the command that
  brought it, or is asked for (`Engine::key_room`). The interface's receive rule has its place beside them
  (**An interface's receive rule**, below). A station's group keys lie
  in their slots' places with their receive frontiers, and what its controller says of one
  (`GroupWord`) changes them at once. **At most one key of an ID is installed**, since a frame names
  its key by that alone: another of its ID takes its place, and where every place is taken the oldest
  leaves. Else keys of different IDs receive side by side, so that what was sent under the last one
  is still received, until a frame comes under a newer one: the round that takes it removes the older
  (IEEE Std 802.11-2024, 12.6.19), since from then on only who left the network sends under them.
  The station's own frame to the group, back from the access point under the newer key, is refused
  before that (`Own`) and removes none: they go with the next frame of another's.
  A key told again with a higher packet number is raised to it. An access
  point's group slots are its group's, whose key it sends under;
- `names`: a peer's two names, the radio's (`Peer`, by which the queues and the
  network know it) and its interface's (`PeerOf`; an access point's is a `Client`). The
  group has the first alone;
- `plane`: an interface's data transmission over the port's transmit book,
  a station's to its access point and an access point's to its clients by the
  same code (`DataPlane`). It has the one table of the interface's peers: all
  that a link is, and what the engine keeps of it;
- `numbers`: a link's Sequence Numbers, a space a TID of a peer with QoS, and a key's packet
  numbers, `CcmpTxPacketNumber`, which lie in the key's place. What is not QoS Data to one peer (an
  interface's management frames, its data to a peer without QoS and to its group) takes the
  interface's own space, one counter that goes on from link to link and from run to run (IEEE Std
  802.11-2024, 10.3.2.14.2). Whoever wrote a frame, it is numbered here, as it is laid;
- `network`: the contract with the network, on another task or hart: what it takes of
  received frames (`Receives`), and how it is lent the buffers it writes what it sends in
  (`Sends`, below);
- `queues`: for whom the network has something to send (a bit a peer and a user
  priority), and whose turn it is by the air each took (`TxQueues`, below). It holds no work;
- `own`: the frames that are no data of the network's, the engine's own and the controller's (**What
  the engine writes itself** and **What a controller commands**, below): the line of each writer
  (`own::line`), their publication and their end;
- `engine::access_point`: what an access point's controller commands, by four lanes
  (`AccessPointCommanded`), and `engine::given`, what the controllers of both roles do with a peer;
- `engine::station`: what a station's controller commands (`StationCommand`), taken by
  `Engine::command`, and each command's end (`StationEnd`), given by `Engine::ended`;
- `engine::end`: the engine's end with its installation (`Engine::ends`). Behind the retirement it gives
  back all that it has of its composition: the end of each command that was not asked for, with its
  ticket and its rooms, and every other room, a written key's or a BSS's that no stop ended. It refuses
  nothing, and its gate makes the right that the release takes (`RoomsHome`);
- `events`: what the plane reports (`DataEvent`: a lost MSDU or MPDU with
  its reason, `DataLost`, how an aggregate settled, `AggregateSettled`, its link ended or not, and a BlockAck that said
  more than was sent, `BlockAckOverstated`, or nothing of some of it, `BlockAckStartsAhead`)
  to the `&mut impl EventSink<DataEvent>` its caller lends `completed`,
  `stop` and `withdraw_unpublished`;
- `cost`: what one attempt of the network's data costs on the air
  (`single_cost`, `aggregate_cost`): each transmission's PPDU at the rate
  it went at, the control exchange that protects it, one SIFS and the response at the lowest
  mandatory rate of its
  modulation class; the exchange alone for one that drew no CTS; nothing for a transmission
  that never reached the air,
  unknown where a rate cannot be timed or the end is not known;
- the A-MPDU bound (`PpduLimit`: the port's subframes, the lower of the
  peer's Maximum A-MPDU Length and the port's length at the
  aggregate's rate, and what its PPDU holds in its time on the air), made at
  each publication of the rate the aggregate goes at, which also gives the
  least octets of a subframe for the recipient's minimum MPDU start spacing
  (the plane counts the delimiters once, for its bound, for the device's
  chain and for the settlement's cost), and the attempts an
  aggregate's member may miss
  (`AggregateRetry`) under its peer's transmit agreements.

**When the engine wants a call.** A section answers only whether the intake owes a round
(`Rest`): what a receive round left in the ring is the port's to say, whose receive fact stands
for it. By the clock it wants one at `Engine::deadline`: the first moment at which what
waits for the network is late, a hole is given up, or an agreement was idle too long. It is
read of what stands, at any time, so no section's answer can lose what an earlier one named.

**An interface's receive rule** is its controller's, set through the engine
(`FlowingData::rule`: not set, or set and changed or ended) at the interface's own address.
Until it is set the hardware receives nothing for the interface, and the radio's stop ends it.

The engine's receive half. Each section that touches received units
(`Engine::received` at the ring's signal, `returned` when the network gave
lent units back, `due` at the engine's deadline, a link's hold or release,
and the data's stop) opens one
round over the port's receive (`Round`) and closes it. A unit stays in the
port's staging place from the ring's service to its return; the engine
reads it there and routes it: a management frame and EAPOL to the
controller, on loan with a ticket (`Told::heard`; **What a controller hears**, below); a data
frame of a linked peer to the network; anything else back to the ring at
the round's close. The ring is read in every round while places are free: a management frame,
EAPOL and a BlockAckReq pass at once, whatever waits for the network. A
data unit for the network is read whole once, and nothing is written into it.
It is lent to the network while that gives a cell for it (`Receives::give`,
`LendsUnit::lend`): **an A-MSDU is one loan too**, whose MSDUs the network reads
where they lie, in any of its turns (`lent::LentData`, `NextMsdu`), and which
holds one staging place until the last of them is read and it is dropped. Else
its MSDUs are copied, each once, into blocks of the network's own that its end here
already holds (`Receives::places`, `CopiesFrames::copy`), as many as it gives: how many a unit has is
never a reason to refuse it. Else the unit waits, taken, with what is left of it, behind
what already waits, in the order of the moment each began to wait. **It waits in the last
place as in any other**, and from there on no round reads the ring until nobody waits for a network
(`Engine::reading`): what waits is handed on as there is room or ends as late, and one round then takes all that lies
in the ring. While places are free the ring is read in every round, whoever waits. What the MAC finds no buffer for
is not acknowledged, and its sender has it yet, so frames that the network cannot take cost no round each. While the ring
is left, the port's receive fact is no work for a pump. A client's first data, which waits for its link, neither begins
that nor holds it. Beacons and the controller's frames lie in the same ring and wait with it, for `late` at the most a
time that the places fill. In the last place a unit is copied where
it can be, and lent only else, for a loan has no time of its own; and where every place is lent or retained, the
oldest hole gives way. A unit in the last of the few places where the port
joins those of several buffers is not lent to the network (`UnitHandle::Last`), which could keep it: it
waits as any other and goes by copies alone, and a hole of its agreement does not hold it
(`FlowingData::windows_moved`). It waits while nobody asks for that place: where the port says that its ring
stands for one (`Round::stands`), everything that is received stands with it, of every interface, so what is
left of the unit is refused behind all that the network had room for, and counted beside the others
(`UnitsInParts::gave_way`). What was refused of a unit is counted by the MSDU, and the units that
went in parts beside it (`FlowingData::units_in_parts`). A unit that waited `late` (a policy
value the composition gives `Engine::place` beside its `Lending`) from its own
moment is refused at the head, every late head in one round; a waiting
unit of a held link is refused when it reaches the head. Data that does not
decapsulate is refused for its own reason in the round that offers it,
before what waits, its place and its link: it never waits. A data frame
of a held link and protected data without the port's evidence of its
integrity are refused; the refusals are counted
by reason (`FlowingData::refusals`): late, and no place to wait, which is of a unit that gave its long place, each
have their own count. After the data's stop nothing is delivered: what waited
and what the ring stages go back unread, and the rights come home once
nothing waits; the units the network holds are the installation machine's
to wait for (`UnitsHome`). The rule is `design/engine-model-rx.py`'s, and
the crate's search over the real engine checks its properties by the same
numbers.

**A search has a short run and a full one.** The short ones are the ordinary tests, which take less than a minute of a
debug build together. A search that takes long is there as far as so many first moves (`Reach::Moves`), and its site says
how many: a search takes the shorter orders first, so every order of that many moves is in it, and each fact that the
whole one must reach is reached by then. The full ones are tests of their own, `#[ignore]`: the same search whole
(`_whole`), or at wider bounds that have the ordinary ones in them (`_at_the_wide_bounds`, `_at_the_mutants_bounds`). CI
runs them all in release once a day, and so does
`cargo test --release -p oer-protocols-ieee80211-core-datapath --lib -- --ignored`.
Where a fact needs the wide bounds to be reached, the narrow search does not ask for it, and its
site says so.

**What a controller hears** (`heard`). It stands on another level, so a management frame or EAPOL
goes up on loan, whole, with its header and evidence (`Heard`), and its ticket comes back with
the word that it was read. The tickets rest at the radio's end of the lane, in the `UnitDesk`,
which the engine asks for one a frame; the installation has as many as units may be out, four
(`Shares`). What was lent is never taken back for a later frame: that one is dropped, and counted
by its kind (`Unheard`). The MAC acknowledged it, so nobody sends it again.

| Kind | Which | Out at the most |
|---|---|---|
| `Stranger` | of somebody who joins our access point, or overheard | two with the next, one an address |
| `Lost` | the word that an address without a link sent to our access point what only a client may | one over all addresses |
| `Open` | in the open, in the name of a linked peer or of the access point whose BSS the station's rule names | three with those, one a client, two of a station's access point |
| `Beacon` | the same, a beacon | one of the station's two |
| `Handshake` | EAPOL in the open: of a client that does not carry yet, and of a station's access point always, before the link too where its rule names that one | all four, one a peer |
| `Proven` | verified under its peer's key | all four, one a peer |

- **The word of a stranger** (`Told::stranger`) goes up in the order of the frames, with an address and a ticket and no frame: it
  takes no place of the port's. Without a ticket it is dropped, and counted with the strangers' frames. One is out at a time,
  so a flood of them leaves the other ticket of the strangers to who joins.
- So no management frame that anybody can send takes the last unit. Forged EAPOL can, for a
  handshake's messages come before there is a key; it holds no verified frame of its peer up.
- The price of the kept beacon: with it and one more open frame unread, a Deauthentication that is
  not protected waits for its repetition.
- EAPOL in the open of a client whose data goes under its key is dropped.
- **Each ticket that is home has a place** of the port's that no data takes (`Section::places`), beside the
  one through which the ring is read; a window and the units leave that one free, or the desk does
  not build (`UnitDesk::new`).
- A Public Action to a group that names no BSS (IEEE Std 802.11-2024, 9.3.3.1) is for both
  interfaces: one unit, which both controllers read (`Readers::Both`).
- A run begins with every unit home (`UnitDesk::is_whole`).

**Where the radio is** (`engine/radio.rs`). There is one gate for both interfaces, so a part says by
itself whether its frames go on the channel where the radio stands. Both ends of a
move are operations of what the gate is now (`Engine::gate_now`): over an open one the radio is to leave
(`OpenEngine::leaves`, which says for whom), under a shut one it arrives and the gate opens
(`ShutEngine::arrives`). Another order does not compile, and a gate that closes offers neither. What
lies between is the [machine that walks a move](../installation/README.md#a-move-of-the-radio). The parts are told in one place (`Parts::radio_is`).

| | On its channel | The station is away | From the access point's switch on, until the radio moved |
|---|---|---|---|
| a station's data, and what the engine writes for it | goes, but in a silence | rests | |
| a controller's frame `FrameGoes::Home` | goes | waits, until its time | waits, until its time |
| one `FrameGoes::On` a channel | goes, where that is the channel | goes, where the station is there; else it waits, until its time | goes, where that is the channel |
| the BSS's beacons, Probe Responses, its group, its clients' data and replies | go | rest | rest |
| what is heard for the access point | is its | is `Foreign`: whoever uses a client's name there is not on our channel | is its |

- **What rests keeps what it has.** No frame of it is attempted, no lesson is drawn, no buffer lent. Its
  times run on: an MSDU's life, a frame's `until`. It names no deadline but those, so no target time
  that passes wakes anybody, and none is made up for.
- **The group's window ends** as its interface begins to rest.
- **A frame for another channel names it**, and goes while the radio stands there, whoever it came for. So a
  probe can be laid before the move that it is for, and one that is late goes on no other channel. The
  engine asks the port where it stands. Such a frame of a controller's has a list of its own
  (`OwnList::Elsewhere`), so what waits for home or for a third channel does not keep it back; frames for one
  place go in the order they were given. A narrower channel is on a wider one of the same primary.
- **A station is silent around a move of its network** (`HeldFor::Silence`): from its controller's `Rest`, and from the
  port's move for good by itself. That is a held link's state, which keeps what the link is behind it: carrying, held, or
  waiting for a frame under its key. Nothing goes on the BSS's channel, whoever wrote it, and what comes is taken. A
  `Rest` ends with its release, with the move, whose silence takes its place, or with the link. The silence behind a
  move ends with any frame of the access point's that came on the new channel, or with the link. What waits in either
  ends by its own time.
- **A station is silent in its network's quiet intervals** (`QuietInterval`; IEEE Std 802.11-2024, 11.8.3). Its controller names
  the next one before it begins, and a later word takes the place of the one before. It is no state of the link: up to its
  beginning all goes that ends by it, with what goes ahead of it and with its answer. One question is asked where a chain
  begins, of data, of a chain that was ready behind another and of an own frame, and its answer is a time: how long the chain
  may wait for the air, which is rounded down and becomes its lifetime in the port (`Ends::waits`). An aggregate is as long as
  that time lets it be. What the port takes back at the beginning made no attempt, and goes again behind the end with the
  window as it was; an MSDU grows old meanwhile, and an own frame ends by its time. The engine asks for a look at the end of each
  interval, whether something waits or not. **The beginning that it is told lies before the network's own** by more than a pass
  lasts, for a chain is reckoned from the beginning of its pass: the station's role keeps one TU in hand there
  (`IN_HAND`), which covers that and how late a beacon was read. The interval is of the network's channel: a probe on another goes, and our access point beside the station is
  another network. What comes is taken, and **the MAC goes on answering it**, by Ack, BlockAck and CTS: a NAV, which is what the
  clause asks for, holds none of these back. A chain that lay in the port before the interval was told waits by the lifetime
  that it has.
- **A station that leaves for a while takes what still comes** (`HeldFor::Leaves`). From its controller's `StationIs::Away` on
  its own data rests; its word that it sleeps goes behind what is on the air, and the access point sends until it has heard
  that. The MAC acknowledges those frames, so one that was refused would be sent by nobody again and would be a hole of its
  agreement. A link that was held before refuses on, and one that is held behind it refuses from then. Behind the word nothing
  of the engine's goes until the station is back: each frame of it would say that the station is awake (IEEE Std 802.11-2024,
  11.2.3.2).
- **A wider channel of the same primary is no other place** (`Leaves::Widens`). The gate shuts for the retune, so a chain on
  the air ends first; behind it nobody is silent, a BSS of ours runs on, and what was laid for the stay goes. Links, numbers
  and agreements are as they were. How wide a frame goes from there on is the BSS's rules' to say (`BssData::widest`).
- **A sleep is no other place either** (`Leaves::Sleep`): the radio stays on its channel with RF closed and the gate shut. A
  radio with a BSS of ours does not sleep (`Stays::Listens`), for its clients send as they like. `Engine::waits` says whether
  somebody waits for the air: data for the access point, in the network's storage or in the port, a reply, a question or a
  frame of the station's, its word where it is, its stop, data that came to it behind a sleep though the access point was told of it, for that word was not read, or a BSS of ours, one that starts during the sleep too. What is on the air does not wait: the shutting gate does for it.
- **A stay has a name** (`Stay`), which is the engine's alone: what it wrote for one stay is over behind it.
- **A BSS leaves its channel by its own word alone.** `Leaves::Bss` takes the `Announced` that its last
  switch ended with. An earlier one, one of a BSS that stopped, and a move for good without any are
  refused (`Stays::Unannounced`), and the gate stays open. So does one to another band: a link does not
  outlive its band.
- **A BSS whose radio went by an earlier word than its last is lost** (`beacons::Channel::Lost`): it is on
  neither channel, and rests until its stop. The machine that walks a move does not come to it, since
  it begins at the switch, behind which no order is taken.
- **A switch that begins while the station is away waits for it.** The BSS is silent then anyway;
  home again it rests at once, and the radio may leave with it.

**A client's first data** comes a moment behind its Message 4, which its controller reads on
another level before it lets the data go. From EAPOL of a held client on, two verified units of it wait
in a place of their own, four of all clients, while a place stays free (`Stands`). They are in no line of
the interface, so they stop no other client's. The release lets them go before what came later;
the link's end, its key's, or `ReceivePolicy::first` from that EAPOL on sends them home. No fragment
is kept so. Without that EAPOL data of a held link is refused.

**An access point's first frame says that it has our Message 4.** It sends under the key once it verified
the message (IEEE Std 802.11-2024, 12.7.6.5), and the message's acknowledgement may be lost. So from a
station's frame with `Then::Release` on, the first data to the station alone that the pairwise key
verifies opens the link and is delivered, and the frame's end is `Delivered` whatever the air said. A
frame to a group, one in the open and a fragment open nothing, nor does any behind a farewell.

**What reaches the network is fresh, and once.** The hardware decrypts a
frame and checks its integrity; it compares no packet number and hides no
duplicate. Of the frames of one key and one lane (a TID; a frame without QoS
counts in TID 0's, IEEE Std 802.11-2024, 12.5.2.4.4, note 3) the network and the
controller get each packet number once, in rising order, and of a peer's retries
one. The shared lane has its price: a frame without QoS passes no reorder, so what
an agreement of TID 0 holds behind a hole as it comes was sent under lower numbers
and is refused as it leaves (`Replayed`). A data frame of a link passes, in
this order, and each refusal has its count (`RxRefusal`):

| Check | Refusal | State, and its life |
|---|---|---|
| the port's evidence; the installed key by the frame's address (the pairwise one, or the group's), its CCMP header naming the same | `Unverified`, `NoKey` | the key's place |
| the link's hold (not for EAPOL) | `LinkHeld` | the link |
| our own group frame, back from the access point (IEEE Std 802.11-2024, 10.3.6) | `Own` | none |
| the duplicate filter; a look at the lane's highest packet number | `Duplicate`, `Replayed` | changes nothing |
| the reorder, when an agreement orders the frame | `Reorder` | the agreement |
| as it leaves the reorder: the packet number taken, the Sequence Control kept for the filter | `Replayed` | the key's installation; the link |

A protected management frame to us alone passes the first check and one counter of its own, of
all that the peer sends (IEEE Std 802.11-2024, 12.5.2.4.4), which is taken as the frame is read: the
controller gets it opened behind its CCMP header, once, and reads the port's evidence of it. One
to a group is protected by its MIC element, and its controller checks it.

A frame's Sequence Number is not authenticated, so the look before the
reorder keeps a recorded frame from moving an agreement's window. An
unprotected EAPOL frame of a protected link can be anybody's: it goes from
the ring to the controller beside the window and the filter. An A-MSDU with
EAPOL in it is refused whole (`AggregatedEapol`), and so is one that carries an
MSDU its frame may not, by the MSDU's own addresses (`AmsduAddresses`, IEEE Std
802.11-2024, 10.11): to a station each MSDU is for the frame's receiver or for a
group and comes of one device, to an access point each comes of the frame's
transmitter. Who holds the group's key alone reaches no station's own address by it,
and a client does not send in another's name. An MSDU to a group that the station
sent itself is left out, the others of its unit go on (10.2.8).

**A link is made held or carrying** (`FreePeer::link`, `Carrying`), as its
controller says: a protected network's is there before its keys, held, and
only EAPOL and management frames go through it.

**A link does not say how its data is protected**: its interface's receive rule does
(`RuleIs::Set`), once, for every link and for the group. Each data frame's header is made of the
link's ends and of that rule as the frame is laid, and a controller has no place to say another
word. An interface without a rule is no open one: its peers and its group are lent no buffer, and a
frame whose rule left while the network wrote it is left behind (`NotTaken::LeftBehind`), as one of a protected
link whose key did. So a controller
sets the rule before its first link.

**A link's end takes its keys down** (`LinkedPeer::unlink`): the group's at
once, the pairwise one once nothing written under it is on the air, its
frames refused from the asking on. A link made anew finds the places empty or
being written, never installed, and data flows again only once the places
rest at the radio's stop (`EngineData::Rested`): no key outlives what it was
for. The crate's search of links and keys (`engine/tests/search_keys.rs`)
holds it: the model port stamps each frame with the installation it was
decrypted under, and nothing is delivered of another link's.
What is sent is held by `engine/tests/search_seals.rs`: chains of a sealed link on two
hardware queues beside its key's removal, installation and renewal, where no key is written
under a chain that it seals and no packet number goes with two frames.

A frame of a key may be read after the key has gone: it lay in the ring, or it ran on
the air as the key was written. The port says so of the unit
(`RxCryptoStatus::VerifiedUnderAnEarlierKey`), and the engine refuses it
(`RxRefusal::EarlierKey`) before any number of it is looked at: its packet number is
of the earlier key's replay counters (IEEE Std 802.11-2024, 12.5.2.4.4, a), and counted
under the present key it would bar every frame of that key with a lower number. So a key
installed in an empty place counts from its beginning, and a removal waits for nothing
received.

**A key put in the place of the link's** (`InstalledKey::renew`) lets the link go
on, its agreements in both directions with it: no key ends an agreement (IEEE
Std 802.11-2024, 10.25.4, 11.5.4), and an access point that ends its own at a
renewal sends its DELBA, which is followed as any other. No frame is judged by
the numbers of a key it did not come under, and none goes with a number of the
key before:

- **received:** as the renewal is asked, the ring is read, the holes of the peer's
  agreements are given up and what waited goes to the network in its order, all
  under the old key's numbers; the windows begin after it. What lands meanwhile is not
  waited for: a round takes one unit of the ring at least, and a ring holds
  `ReceivePort::RING` of them at most, so the reading ends after as many units or rounds, however busy
  the air. From then on the old
  key's frames are refused, also one that ran as the new key was written. A frame lost in a hole, or refused so, is lost:
  both keys have Key ID 0 (12.6.19);
- **sent:** the write waits until no chain of the peer is on the air, and nothing
  goes meanwhile, so no aggregate has frames of two keys. What waits in the port
  then, a retry among it, takes the new key's next packet numbers in place
  (`DataPlane::renumber`, `TxPort::rewrite`) and keeps its Sequence Number, its
  Retry bit and its attempts, whatever chain of another client is on the air. Its record takes
  the new key's serial with the number. A frame goes under the key of its record or not at
  all: a sealed one whose serial is not the installed key's joins no chain, and at the head of
  its queue it is withdrawn and told as left behind.

**What an access point is told of its clients** beside their frames is a stranger alone
(`Told::stranger`), before the frame's own way: data, a PS-Poll or a BlockAckReq came from an address that has no
link. Data that is sealed says it too: the port has no key for it and gives its header alone (`RxHead::Keyless`), which comes
to nobody and tells nothing of a client that has a link. That a client fell asleep, listens again or polls the engine reads from the ring and acts on
itself. A poll that names another identifier than the client's own is ignored.

When a client was last heard is read by the client's command (`ClientWord::Reads`), and the answer has
two instants: of any of these frames, and of a frame that the client's key verified and
whose packet number was new; before the first, of the link's making. But for the second none of
this is authenticated:
CCMP does not cover the Power Management bit, and a Null and a PS-Poll are not
protected, so whoever sends in a client's name can put it to sleep, as at
every access point. The engine has the interface's own address from its making
(`Engine::addresses`): with no client linked a stranger's frame would otherwise be nobody's.

**A client that sleeps** (IEEE Std 802.11-2024, 11.2.3.6). Whether a client listens is
the engine's state, written in the round that reads its frame, and nowhere else: by the Power
Management bit of a data frame, a Null or a management frame that ends an exchange (no more
fragments follow), but for an Authentication and a (Re)Association Request. In a management
frame to an access point that its sender is not associated with the bit is reserved (9.2.4.1.7),
and who asks to join says that it is not: such a frame in a sleeping client's name would send
all that waits for it past it. A client listens from its association on. The controller's hold is
another fact, whether the link has its keys, and what a sleeping client sends is received.

| Event | It listens | It sleeps | It sleeps, and its poll is open |
|---|---|---|---|
| something waits for it | goes in its turn | stays, and the next beacon's TIM says so | the same: another poll brings it |
| it says that it sleeps | nothing goes from this frame on, what is on the air settles | nothing | nothing |
| it says that it listens | nothing | all goes; the section answers `Rest::Round` | the same, what a poll brought among it |
| it polls | nothing | one MSDU, or a Null when nothing waits | nothing |
| its chain misses | kept, and goes again | kept, and stays: no lesson for the rates and no attempt of its frames | goes again within its plan; a chain from before the sleep as when no poll is open |
| a chain from before the sleep is delivered | | nothing | the poll is over, while nothing went for it: the client takes that chain for its answer |

- **A poll brings one frame**: a reply of a receive agreement that the client is owed, which is
  buffered as an MSDU is (IEEE Std 802.11-2024, 11.2.2), or else one MSDU, of the highest access
  category that has one, in one MPDU whatever its TID's agreement. It is open until that one was
  delivered or given up. When
  nothing waits, or what was said to wait is gone, it brings a Null that says so (11.2.3.7), a QoS
  Null to a QoS client: the client need not listen until the next beacon. It is on voice's queue and
  has one plan as any answer; what comes for the client before it went it says by More Data, and
  the next poll brings it. A client that wakes needs it no more. It is no frame that waits: no TIM
  counts it, and it answers no later poll.
- **More Data is written as the frame goes** (`TxPort::rewrite`), again after each miss: whether
  anything else is laid, is being written or is said to wait at the network. It may promise
  too much, as the network's bit may, and never too little of what the network said. A frame that waits has it clear, so a client
  that listens never reads it.
- **An MSDU's lifetime counts from when it could go**: from its laying, or from the waking,
  the poll or the release that let its link's data go, the later of the two.

**An access point's group** is a peer of the radio and no client (`GroupPeer`). Its frames wait
in the network's storage as a client's do, are lent buffers and take their turn of the air by the
same rules. No name of a client is its, so it has no agreement, no pairwise key and no poll. The
controller links it (`FlowingData::group`, `NewGroupLink`) with its rate, a basic one, and
installs its key.

| Event | Nobody sleeps | A client sleeps | A DTIM beacon announced it: its window |
|---|---|---|---|
| something waits for it | goes in its turn | one frame is laid ahead, the rest stays | goes at once, before any frame of a client, and in best effort before the station's |
| a DTIM beacon went | what waits goes | the window opens | it is as long again, but behind its last frame |
| the last sleeper wakes, leaves or is held | | all goes, its lifetime from now | the same |
| a client's frame waits | goes in its turn | the same | waits for the window's end, a poll's answer too, and bars nobody |
| the station's frame waits | goes in its turn | the same | goes; in best effort where no frame of the group lies |

- **It has one queue**, best effort, without QoS. A receiver keeps one replay counter for its
  frames (IEEE Std 802.11-2024, 12.5.2.4.4, b)): of two queues the one that overtakes would
  have the other's refused.
- **The window ends** with the frame that says that no more follows it: whoever sleeps listens no
  longer (11.2.3.7, e)). It says so when nothing waits beside it, or when as many have gone as
  waited at the beacon at most, or as the BSS's `GroupWindow` lets go, the access point's policy
  (11.2.3.6, g)). What comes behind it waits for the next DTIM beacon: the window is a share of the
  air, and the figures stand at that type.
- **A frame goes on the air once**, at the rate of the group's link. Nobody acknowledges it: the
  group has no rate controller. One that the port ended before the air goes again,
  in the window yet, which nobody has heard the end of.
- **Its packet number is drawn as it goes**, with More Data (`TxPort::rewrite`). So nothing goes
  under the last number drawn again, which Message 3 tells a client that joins
  (`ClientReading::group`), and a frame that lies here then is above it.
- **Its frame ahead is not given up** for another's data. A group that has no buffer at all, or
  whose key left, does not keep the clients back in its window: their frames may have every buffer. One that is
  being written does: the network has the flight of the frame before it to answer.
- **A beacon says what the group's place is**: nothing, frames that
  wait, or an open window, which the bit of the beacons behind the DTIM one stands for.

**An access point's beacons are the engine's** (`engine/beacons.rs`). The BSS's start starts the
interface's TSF, and each target time (TBTT) is the TSF's zero and so many intervals
(`oer_protocols_ieee80211_wire::tsf::Tbtt`), however late a beacon went. The first beacon goes at
the zero and is a DTIM one.

- **It is written at its time**, with the TIM, the DTIM count and the protection that the members
  ask for then. What the engine knows by then is what it says.
- **It goes before every other chain**, the station's too, by a contender of its own
  (`TxContender::Beacon`): PIFS and no backoff. Where the port has it on voice's hardware queue it
  waits for voice's chain.
- **Nothing else of the access point's starts from a TBTT to its beacon's end.** That is read from
  the beacon's state and kept nowhere (`Part::beacon_goes`): it ends as the beacon went or was
  given up, and as the next TBTT comes at the latest, also when the last beacon still has the
  buffer and none was written.
- **It is given up at the next TBTT.** One that never went opens no window for the group.
- **One that lost its slot to another queue of ours has made no attempt** (`own::own_tried`): it goes
  again at once, the same frame, until the next TBTT. Its one attempt is for the air. Every other
  frame counts a lost slot as an attempt (IEEE Std 802.11-2024, 10.23.2.12.1).
- **A beacon and a Probe Response are of the stay on the channel in which they were written**
  (`LiesFor::Stay`): one that waits as the radio moves does not go on the channel that it comes to.
- **A switch of the channel is announced by the target times** (`BssCommand::Switch`,
  IEEE Std 802.11-2024, 9.4.2.17 and 11.8.8.2). It is made at the first TBTT that is not before the
  instant it was ordered for, and each beacon and Probe Response says how many are left, a TBTT that
  brought no beacon counted as any: one in the last beacon. A count that the field does not hold is
  not said: the announcement begins 255 TBTTs before the switch. The command ends as it is
  taken, with the instant of the switch, or as too late when no beacon goes before it. A later order
  takes the place of the last until the switch began. From the switch on nothing of the interface goes
  on the old channel, its clients' data neither: it rests until the radio has moved with it, or it
  stops (**Where the radio is**, below).
- **Who looks for the network is answered by the engine**: a Probe Request to our address, to the
  BSS or to everybody, of our name or of any, gets a Probe Response, transmitted once and given up
  after `BssSays::answers`. One is out at a time; another request meanwhile is dropped, and its
  sender asks again. No Probe Request goes to the controller.
- Both have a line and a buffer of their own (`BEACON_LINE`, `PROBE_LINE`), which the network's
  loans leave free.

**An access point forwards no EAPOL.** What a client is sent of EAPOL is the
controller's alone: a frame of that EtherType the network wrote is refused
(`IntakeRefusal::ForwardedEapol`), whoever it is for (Wi-Fi Alliance WPA3
Specification 4.0, 14.9). A client's own, received, goes to the controller and
never to the network.

**Where it lies.** Each table of the engine, each part and the engine itself has a place in
one room (`RoomOf`), and the engine holds the filled places (`Occupied`): so nothing is
built beside its place but what is small, and no frame of `Engine::place` has a table. A table
that is alike for every engine is filled by a constant whose octets are nought where the
table is large; one with a right an element (the keys, the groups' keys, the agreements' banks),
an element at a time (`PairwiseSlot::onto` and the others'). A room names its installation's brand and
so is no static: the composition has a static of octets, `Ground<{ size_of::<RoomOf<..>>() }>`,
and each installation lays its engine on it, `Engine::place(ground.lay(), (TwoShares, ..), ..)`, one after another.
The room and the fragments' contexts are lent for a lifetime of their own, which the installation's
outlives. The engine is let go with its handle, in whatever state it is: each table drops
what it holds, so a unit's buffer goes home and a key that waits to be written is erased.

**An MSDU in fragments is delivered whole or not at all.** The hardware gives
each fragment as an MPDU of its own, decrypted by itself. It passes the checks
above, takes its packet number and is copied into its MSDU's context, so its
unit goes back at the round's close. The contexts are the composition's memory
(`FragmentContext`, given to `Engine::place`; three at least, `LEAST_CONTEXTS`, as the standard
asks, or the engine does not build) and their rules `upper-mac`'s `fragmentation`: one
transmitter, receiver and TID, one Sequence Number, parts in order, all protected or
none, each packet number the last one's next. The engine adds that they are of
one key and one link: what a peer began goes on with nothing after its link's
end and its key's removal. The whole MSDU is offered to the network as one
frame to copy; it waits in its context, in the order of the pressure rule, and
holds no place of the port. What waits for the network has a slot of its own, a
unit its place's and an MSDU its context's, so none is refused for want of one. The tables have a
row for each of the port's places and no more: the engine's `STAGING` is the port's, or it does not
build.
A fragment is refused (`RxRefusal::Fragment`) when
it is a group's or an A-MSDU's, when an agreement orders its TID, since its
packet number would bar the frames the reorder holds, and when its MSDU is
EAPOL, which the controller reads from the ring.

**A window can be moved by a stranger, and goes back to its peer.** A
BlockAckReq is an unprotected control frame, and an ADDBA Request is one of a
peer that does not protect its management frames: a forged one moves a window
ahead, and the peer's own frames lie behind it. A frame recorded while its
original waits behind a hole of the reorder moves it too, sent again as another
Sequence Number. What tells a wrong window from an old frame
(`RxBlockAckSession::arrives`):

- **a protected frame, its packet number.** One above every one taken of its
  peer and TID was sent after all of them, so it is not old. The window begins
  at it, and what was retained is released. A late frame of a hole given up has
  a lower number and is refused before the reorder;
- **an open network has nothing**, and the vendor's rule alone: the frames up to
  the agreement's first one in an aggregate bring a window back. After it a
  frame behind the window is taken for an old one, so a stranger's BlockAckReq
  holds the peer's TID down until its numbers reach the window, up to 2 047
  frames.

The window begins anew in the port as well, its agreement ended and added in
one step: the hardware's scoreboard was moved with it, and acknowledges no
aggregated frame behind itself (IEEE Std 802.11-2024, 10.25.6.3). Each of a
stranger's frames costs its peer at most the frames that were lost on the air
before the one that brings the window back, and none is delivered twice.

An access point's clients are checked so each under its own key, and a
protected frame of one without a key is refused (`RxRefusal::NoKey`). These checks are the
only ones: the
station's machine (`oer-protocols-ieee80211-core-roles-sta`) keeps none of its
own. It has its link made at the association, held
until its keys are confirmed, since the engine hears EAPOL and takes keys of a
linked peer only.

**Two interfaces.** A station and an access point are two parts of one engine
(`Engine::station`, `Engine::access_point`), each with its own data's state, BSS, links, keys
and agreements.

- **A peer has one name over the radio**, the station's access point first, the clients
  behind it and their group last. An interface's view takes its own names alone: the station's
  `FlowingData::access_point` takes none, the access point's `FlowingData::client` a `Client`
  of its count, so another's name does not build. A view gives the radio's name out
  (`LinkedPeer::peer`), and `Engine::whose` leads back.
- **Whose a received frame is, its header says**, since the hardware does not. Asked once a unit,
  the station first:

  | Frame | Whose |
  |---|---|
  | data from the DS, to the station's address or to a group | the station's |
  | data to the DS, to the access point's address | the access point's |
  | a PS-Poll, a BlockAckReq | the interface's at the receiver's address |
  | management to one address | the interface's there; to somebody else's, the station's to overhear: who scans takes every Probe Response (11.1.4.3.2) |
  | a Probe Request to a group | the access point's, which the engine answers, unless it names another BSS |
  | a Beacon | the station's |
  | any other management frame to a group | the access point's when Address 3 names its BSS (9.3.3.1), else the station's |
  | one that says that we sent it, anything else, and every frame of an interface whose data does not flow | nobody's: back, counted (`RxRefusal::Foreign`) |

  A device that is our access point and our client at once is two peers. The two own addresses
  are one value of the radio, two different ones (`BothAddresses`), given as the engine is made
  and changed while the radio is stopped alone (`Engine::addresses`). A frame for a controller names its peer, or the
  interface that a station without a link sent it to (`FrameOf`).
- **Each interface has its own network**, and what waits for it is a line of its own: one that
  takes nothing holds the other's units nowhere but in the port's places. Every frame is given
  with its peer (`Receives`), since the header of a frame to a group does not say which
  interface it came to.
- **The air, the buffers and the places are the radio's.** The accounts of both interfaces'
  peers are one set, so a peer waits for its turn among all of them; a buffer is free, and a
  held client gives one up, whoever asks. Both reorders retain in the port's one set of
  places: a unit in the last one makes the oldest hole of both give way.
- **One interface stops whole, by its command `Stop`, and leaves the other's as it was.** What
  the port holds of it goes in one order: the receive rule, so that nothing more comes; the
  links, each with its agreements and its key, a key once no chain under it is on the air;
  an access point's TSF, the last. What waits of it for the network goes back from wherever it
  stands, a chain of it on the air settles as it ends, teaching nothing, and it sends no
  beacon from the command on. The stop is told once nothing of the interface is left, and it
  begins again on the same places, whatever chain of the other is on the air then.

**The receive agreements of all peers are one store of the interface**,
`upper-mac`'s `RxBlockAckStorage`: a station's one peer is its access point,
an access point's are its clients. An agreement names its peer and its TID
(`RxLane`), and orders their frames alone. Its banks are the port's slots, a
count of the composition's, and `InterfacePolicy::agreements` says which of
them one peer may have: so many of any TID, or two of which one is TID 0's alone, the other had
only while enough banks are free. A request past that, or with no bank free, is
declined, and its peer sends without aggregation. Each agreement is granted
the whole window: the units all of them retain, of both interfaces, are one pool, the
port's staging places with what is lent and what waits.

An ADDBA Request and an originator's DELBA of a linked peer are the
agreements', read in the round: a protected one that the port verified, and an open one on a link
that does not protect its management frames. On one that does (`PeerLink::management`, which the
controller's handover says) an open Action proves nothing: it goes to the controller, which
changes no agreement for it. It is so for a client as for an access point. An
ADDBA Response and a recipient's DELBA are of a transmit agreement and are
the controller's on every link.

An agreement is added and ended through its place's write, which answers at
once (the data goes on); a request under another dialog ends the old
agreement and adds the new one in one step, with no DELBA, once it is accepted: a refused one leaves the
running agreement as it was. **Every request is
answered**: a reply has a place for each peer and TID, where an ADDBA Response
or a DELBA lies until it is sent, and a newer request of the TID is answered
in place of what was owed before. The section that owes one answers `Rest::Round`, and the
engine writes it in that round.

**A peer that uses an agreement that is not here is told so** (IEEE Std 802.11-2024, 11.5.4): a
BlockAckReq of it, and data whose Ack Policy asks for a BlockAck alone, owe a DELBA
(`UNKNOWN_BLOCK_ACK`), one until it went and none beside another answer of the TID. Such data is not
delivered (`RxRefusal::NoAgreement`).

**An agreement's inactivity begins anew with whatever its peer sent of its TID** (`RxBlockAckStorage::heard`):
data that is taken, a repeat that the duplicate filter or its packet number refuses, a BlockAckReq. It
is counted in one place, behind the route that found the sender and the TID and before any of them is
judged by the agreement. An unverified frame of a protected link is nobody's and counts for nothing.

A data unit under an agreement goes through the reorder, which retains it
behind a hole. A BlockAckReq of the peer moves the window; the gap's timer
(`ReceivePolicy::gap`) gives a hole up at `due`. It is judged behind the units that the
round was given: a hole's frame among them fills it, and one that lies deeper in the ring, behind
more units than one service stages, comes late. So a busy ring holds no hole open. **Where every place is lent or
retained the oldest hole of all peers' agreements gives way**, for none of them comes free by itself: that window
moves past it, and what waited behind it goes in its order. While a unit waits for its network no hole gives way for a
place, since that unit frees one: a ring that was left has holes, whose frames their sender repeats.
So one peer's losses never stop another's data,
and a hole costs no more than its own missing frame while the network can
copy. A unit that cannot be lent is retained behind no hole: the window waits for the numbers
before it no more and begins at it, counted (`FlowingData::windows_moved`), so what was
acknowledged is delivered and the hole's frame, should it come yet, is late. What the reorder releases goes behind what waits, and is refused while
the controller holds the link.

A link's end, and the removal of the key its frames came under without another
in its place, end the
peer's agreements at once, each by its place's write, and what they retained
goes back undelivered; nothing of it is owed. The data's stop writes no end:
what the reorder retains goes back, and the agreements' places rest free at
the radio's stop.

An interface's data transmission over the port's transmit book
(`TxPort`, bound as `EngineTx`: the port's capabilities and its book of
`FRAMES` buffers of `BYTES` octets, a list for each queue of the engine (a
peer and a TID, `QueueId`) and one an interface and access category for what the engine writes
itself (`TxList`), the engine's `Frame` record beside each frame,
which names no queue: its list does). The plane holds no frame
and no book of frames: the port carries each record and gives it back
where it asks of it, at a publication, a settlement and a withdrawal.

`BYTES`, `FRAMES`, `LENT` and `MSDU` go through the engine as parameters. The first two are the port's: as
constants of its trait they could be the bound of no `Length` in the contract, which the language allows a
parameter alone. The last two are the composition's: its network and its engine are built for one value.

The plane keeps two things apart:

| | What it holds | Whose |
|---|---|---|
| `BssData` | the supported EDCA set the chains contend by (its access categories close admission and name each MSDU's lifetime), the BSS's protection facts, how wide its PPDUs may be, its color; beside it each category's contention window | the interface's, once: a station's from its association (`DataPlane::join`) and from what the beacons change (`DataPlane::follow`), and until then the standard's default set; an access point's from its engine's making |
| `PeerLink` | the link's two ends and its QoS (`DataLinkEnds`), the aggregate retry, the HT limits, whether management frames are protected, each TID's `TxWindow` | each linked peer's |

`DataPlane::link` takes a peer's `PeerLink` into its place, a new generation
of the link that every record laid under it carries. A record says of a sealed frame, too, where
its link's key lies and which installation of it (`KeySerial`) its packet number was drawn of;
`DataPlane::stop` ends it and withdraws what waits
of it in the port (`DataLoss::LeftBehind`);
`DataPlane::withdraw_unpublished` withdraws every frame, keeping the link,
before a pairwise key is removed or first installed. `DataPlane::edca` takes another set the BSS announced: the chains that start from then on contend by it,
and each category's window is held inside its new bounds. Each category has one contention
window (`ContentionWindow`), whichever peer its chains go to: at ECWmin from the
BSS's data on, and again once the radio stopped; each settlement moves its category's window
(doubled after a chain that delivered nothing and kept a frame, back to
ECWmin otherwise), and each publication's start draws its backoff in it
from the source its caller lends (`BackoffSource`, the engine's
`Turn::draws`). Behind a chain that delivered nothing, its frame kept or given up, the draw counts from its start (`CountsFrom::Start`),
and else from the idle medium: two of ours that sent in one slot do the same work behind it, and would start in one slot
again, their counts run out before. A start's lifetime is the largest remaining lifetime
among the chain's frames, of its category in the set
(`SupportedEdca::remaining`).

An aggregate is of one queue, so of one peer and TID, by that peer's agreement,
limits and retry; a frame given up moves that peer's window alone and owes the
BlockAckReq to it.

**What waits to be sent lies in the network's storage alone** (`network`). The
network raises a bit for a peer and the user priority it asks for
(`Sends::raised`); the engine chooses who goes next, has a buffer of the port lent for
its queue and grants it (`Grant`: the peer, the priorities, the buffer); the network
writes there the oldest work it has for them, an Ethernet frame whose payload lies where
it is sent from, and answers (`Answer`: the payload's length and whether more waits, or
the buffer unused). So a work is chosen when its buffer is there, and its data is copied
once.

- **Acceptance.** A work is the network's until its answer says that it was written.
  From then on the frame is the engine's: it is laid in the same call, or lost and told
  so once: `MsduRefused` for what it is itself, or `DataLost` with `LeftBehind` where its link, its key or its
  interface's rule left as the network wrote.
- **An answer says how many wait yet** (`More`), and the engine lends as many at once: what waits,
  less the buffers that are out for the queue, which are told of by their own answers; no more than
  the next publication lacks, and no more than `LENT` are out. It is a hint: the network counts what
  costs it nothing, one too many comes back unused, and what was not counted a later answer tells.
- **A bit** says that something waits. It is set by a raise and by an answer that says more waits, and
  cleared by the last grant for what is known to wait or by its link's end. A queue that only asked is
  lent one buffer. "None" clears no bit: a work raised just after it was said would be lost.
- **A grant names a set of priorities**: those asked for that go to one queue now.
  Admission control lowers one to another, and a peer without QoS has one queue for all.
  The mapping is read at each grant.
- **A buffer lent counts as a frame laid.** `DataPlane::may_lend` says whether one may be
  lent: the peer has a link, no other queue of the category that bars it waits or is
  written for (**The air of a category**, below), the
  frames of the queue that wait and that are being written are fewer than its next
  publication takes. Under an operational agreement on an HT link that is the least of the port's
  subframes, the window, and what the time and length bound of the category's last aggregate held of
  frames as long as its own; without one it is one. The bound by time is what keeps the shares of the
  air: a slow client that was lent for a whole chain of subframes would fill the port with frames
  that wait for several chains of its own, and the others' would find no buffer. The engine adds:
  the interface has its rule, the peer's data goes, a protected one's key is installed, the TID is not named, fewer
  than `LENT` buffers are out, and the most of a section (`Lending::section`), whose rest is owed a
  round. The frames a settlement kept count,
  and the hardware queue may be sending, so that the next chain is laid during this one's
  air and published in the turn of its settlement.
- **The network may answer in any later turn.** What ends meanwhile disowns what is out
  (`TxPort::disown`: a link's end, its key's removal, the data's stop) and waits for
  nobody; such an answer finds its buffer nobody's, and a frame in it is told as left
  behind. A frame that comes back while its key is renewed is laid under the installed
  key and rewritten with the others; one of a held link is laid and waits; a named TID's
  number is there once nothing of it is being written. Answers are taken in every state of
  the data, stopped too.
- **It answers its oldest grant within a time**, which its composition states beside `LENT`: below
  the shortest chain that a category sends. The engine counts on it and does not measure it: a
  later network holds the category of that grant for every peer, of both interfaces, until it
  answers, and no frame is lost by it.
- **It has read every unit that it was lent before a grant before it answers that grant.** So its
  word that no more waits for a client speaks of what those units had for that client too.
- **Each grant is answered in the call that takes it from its lane**, and a network that
  stops answers each it holds, unused: a buffer that a dropped future held would be out
  for good.

**A pass costs the clients that are linked, and not the places for them.** Every walk of a section goes
over the peers that have a link (`DataPlane::links`), those of whose key a write waits, or the accounts
that owe something; none goes over a whole table of peers. With two clients on a board a pass of an access
point of fifteen places costs what one of four does.

**A client that is silent costs a pass nothing.** Of nearly all clients nearly always the plain is so: its data goes, it
listens, it is owed nothing and has no time. Each pass looks at the others alone (`Part::looks`), of whom something else may
be so. What is kept of a peer lies in three tables of one type, its link, its key and the replies that it is owed
([`PeerTable`](../upper-mac/src/peers.rs)).

- **The set decides nothing.** It says where a look may be left out, and never what is there: who is in it may be plain as well.
- **Nobody can be passed over by mistake of a place that changes it.** A table gives a peer's place to be changed by one call,
  which puts the peer in, and its fields are closed. Who is in it leaves by one call, `Part::finds_plain`, once a pass.
- **Three things can be found of a client, and it is said once which**, in `Part::finds_plain`: it is plain; it is plain but for
  a time at which its watch will have something to say; or something else may be so of it. The first is asked by no walk, the
  second by the first deadline and the watch alone (`Part::times`), the third by every one. A new state that a pass has to
  notice by itself is added there. In the tests each walk asks those too that it left out.
- A watch has a time where an agreement ends when it is idle. Our access point's image names none, but a client's answer may
  (IEEE Std 802.11-2024, 11.5.4).

**The air of a category is shared by those that ask for it** (`TxQueues`). A queue asks
while its data may go and something is still to go: something waits for it at the network and
it may be granted a buffer, or a frame of it is being written or waits in the port. A held
client asks for nothing, nor a named TID with an empty list, a protected link without its key, any link of an interface without a rule,
or a queue whose last frame is on the air. Each attempt that ended is charged to its queue and
to its peer in that category, and who had less goes first.

- **Who comes among them begins level with the least served of those that stayed**: by its
  work, a release, a key or a new link. When nobody stayed, every account begins anew. So
  nobody is owed the air that others took while it was empty or asleep.
- **Nothing is forgiven.** Who comes back still owes what it had more, and the others' air
  pays it off. An account is its place's: a new client in the place of one that left begins
  with what is left of its debt, a few chains at most, once.
- **Each category has its own accounts**, of both the peers and their TIDs. Under one account
  over all categories a client that speaks, and takes little air, would stand far below those
  that load best effort, and whoever came would be level with it and silence them.
- It is levelled in one place, in every pass of the intake before its grants
  (`TxQueues::level`), and an account is the difference to the least of those that stayed.

**A client whose frames miss holds nobody.** One publication of a category is laid ahead, and
another queue's frames that wait bar a grant; but not those of a queue that had more air. So a
buffer is lent past them, while more than `Lending::left_free` are free, the composition's value. At
the worst, with best effort's frames kept for many clients, so many are left of the port's `FRAMES`,
and a higher category that asks has them. Only first
publications, which take any free buffer, can leave it less, and they do so without this too.

`DataPlane::lay` lays the frame a buffer holds (`TxPort::lay`): the front (the header
from the template with the next sequence number of the TID, the CCMP header of the key's
next packet number, LLC/SNAP) is written over the Ethernet header, by
`DataHeaderTemplate::write_before`, which cannot fail. Both numbers are drawn there, so a
buffer that comes back unused draws none. That `MSDU` octets fit behind the longest front
is checked at compile time.

**On one hart a chain waits for its buffers.** Where the network runs below the data's level on its hart (`Sends::Stands`,
`BelowTheLevel`), a chain of best effort or background that is not whole stays on a free air while the network holds
buffers of its queue (`Form::Whole`). A chain's end that falls into a turn of the network would else find the few frames
that are written and send them, and the next chain would be as short.

- **It goes** once it is whole or its last buffer has come back, written or unused: each answer is told and brings a look.
  A datagram alone has no buffer out beside it and goes at once. So do voice, video, what the engine writes itself, a held
  client's frame, and another queue's chain that has no buffer out.
- **No time bounds the wait.** It lasts to the end of the network's next turn, 1.5 to 2 ms as a rule. Whatever the
  executor runs before that turn is in it: a pass of the PHY's tracking, and **every long stretch of the program's own**
  between two of its waits, for as long as it lasts. The program bounds its stretches; the engine does not.
- A network that is not run answers nothing, and what waits for it lies until it runs again or gives its buffers back.
- With a network on a hart of its own (`OnItsOwnHart`) what lies goes at once, and the condition is not in the code.

`DataPlane::publish` asks the port, for each access category whose air is
free, to publish one of its lists that wait, the one its caller chooses: the
engine's choice is that of its queues, the least air used
(`TxQueues::least_air`). The PPDU is as the rate plan gives it
(`Publishing::Went`, or `Dropped` when none went and a frame that waited was
dropped, or `Nothing`): the head's record names it, an A-MPDU under the TID's
agreement when its peer's rate controller gives it a rate and the record after the
head joins within what that rate sends in the aggregate's time
(`Ppdu::Aggregate`, with the peer's spacing), else a single MPDU (`Ppdu::Single`, one transmission at one
stage: a rate and the response it solicits), so the frames of a TID whose agreement ended and that were never
sent drain one MPDU at a time (**An agreement's end**, below); each next record joins while it is inside the window and within
the bound: a list is of one TID, and a link's end took its frames out of it.
A head whose MSDU outlived its access category's
lifetime (`EdcaAcParameters::msdu_lifetime`) is withdrawn expired, and a
head whose single plan is shorter now than its single transmissions is
withdrawn at its retry limit. Only a head is read so: a frame behind it waits for its turn at the head or for
its settlement. The rate selection answers the kind the plane asks in its
own type (`PlanRates::single`, a retry plan; `PlanRates::aggregate`, an
aggregate's rate) and for the width it names, so no answer is of a kind the plane did not ask. An
aggregate's rate may be asked and not used, so a policy changes nothing by
being asked; `None` for an aggregate sends the head as a single.

**A link has its rate controller** (`RateControl` of the upper MAC, a type of the engine's): it is
made with the link, of what the link was told with it (`LinkRates`: the peer's rates and format, and
its signal in the frame that made the link), and ends with it, so a new link knows nothing of the last
one. An end of a peer's data teaches the controller of its own link; one of a link that ended teaches
nobody. It answers plain rates for a width, and the engine asks with that of the channel that the port
stands on and mints the answer in the call of each publication (`PortRates::on_channel`, `engine/rates.rs`): so a link of
40 MHz whose channel becomes 20 goes at the same MCS on it, a frame that waited over the move too. A stage of a plan that the channel does
not carry falls out. **A single always has a plan**: where no stage is left it goes at the slowest
legacy rate that both sides have, and a linked peer has one that the channel
carries, or its association was refused, by the station
(`StaAssociatedPeerError::NoCommonRate`) as by the access point (Status Code
`DENIED_RATES`). A queue that could not go would hold its category, as the one with the least
air. The
plan is asked at each publication and each settlement, never kept: the
frame's single attempts in which it was on the air pick its stage of the plan as it is now. One whose RTS
nobody answered, or whose slot another queue took, says nothing of the rate: it counts against the plan's
transmissions, and the frame stays at its stage. A frame withdrawn at a
publication under its TID's agreement moves the window past it, to the
number after its own: every number of the TID before the head's left the
port settled, since a TID's frames lie in one list in order and no
chain of its category is on the air while it publishes.

An aggregate's time is the lower of its PPDU's own longest
(`PhyRate::max_txtime`) and what the category's TXOP limit leaves of the
exchange around it: its BlockAck a SIFS after it, at the lowest mandatory
rate, and the control exchange that protects it (`cost::aggregate_air`). The PPDU is within that time
at its rate's own width, the one at which a port sends it. A
limit of zero bounds nothing. The limit is the plane's alone: it is read of
the set in force as the aggregate is published and never crosses the port.
A single MPDU is not cut by the limit: nothing here fragments it.

**A BlockAck is believed about what was sent.** A TID's window keeps the newest number that was on the
air (IEEE Std 802.11-2024, 10.25.6.8), and what a BlockAck says beyond it is told, `BlockAckOverstated`.
A number counts from its chain's end: a chain that was denied the air, that got no CTS or that was
withdrawn sent none; one whose end nobody knows may have.

- *Bits of numbers that did not go yet*: the recipient keeps bits of long ago, and they would tell a lost
  frame as delivered. The frames up to the last such bit go alone, each with an Ack of its own.
- *A window that begins past the next number*: somebody moved it with a BlockAckReq in our name, which
  nothing protects. The answer says nothing of the chain, for its frames or for the rates; what waits of
  the TID, the chain's frames among it, takes numbers from that start on.
- *A window that begins past frames of the chain* says nothing of them (10.25.6.8): the recipient's
  scoreboard may begin behind what it did not receive, while its reorder waits for it. They go again, and
  it is told, `BlockAckStartsAhead`.
- Not told apart: an old bit of a number that no BlockAck showed before it went, and a window that a
  stranger moved inside what was sent.

**An agreement's end** (`DataPlane::agreement_ended`), whoever ended it: what was sent under it and is
not acknowledged is not sent again (IEEE Std 802.11-2024, 11.5.3.4). What waits for its retry is withdrawn
at once, a chain on the air leaves at its end, each lost as `LeftBehind`; what was never sent goes on
alone. A protected peer would drop such a retry by its packet number, and an open one would take it out
of its order. The clause lets the last MPDU be tried once more, first and alone: that is left out.

**The contention window** moves at a chain's end that was a transmission or a collision, and at no other
(10.23.2.2): one that the air was denied to, that was withdrawn or outlived its time leaves it where it
was.

**The next chain is made ready while one is on the air, and goes before the settlement of that one.** At
the end of an intake the engine makes ready, behind a chain out of a category, the category's next
publication when it lies whole: when nothing that the network answers or is granted would make it longer.
Whose it is the accounts of the air say, the chain on the air taken as charged. Its rate is chosen then,
before the end of the one ahead teaches anything: behind a whole end that is one chain's delay in going
up. When the chain ahead ends, the ready one goes first if every frame of the other was acknowledged, its
BlockAck said nothing of a number that never went, and nothing is to go before it; the backoff is drawn
and the lifetime worked out there. What takes it back:

| What | Where it is held |
|---|---|
| a frame missed, no answer, a collision, a reset | the settlement, and the publication behind it as ever |
| a key, the receive rule, a frame withdrawn or written again, the link's end | the port, by itself |
| an agreement that begins or ends, another word of the BSS on contention, width, colour or protection | the plane's methods that change it, which are given the port; a word that says the same takes nothing back |
| an own frame that waits, a beacon that lies, the group's window, a link that is held, a client asleep, the gate, a frame past its lifetime | asked at the end, and remembered from nowhere |

A more important category takes nothing back: it has a hardware queue of its own. Neither does a peer that
came to have less air, nor a client whose poll came behind it: each waits for one chain more, as behind a
published one. `DataEvent::NextChain` tells of each what became of it; the port's probe counts them.

`DataPlane::completed` settles the first chain that ended (`TxPort::settle`):
acknowledged frames are delivered; missing ones are kept where they lie,
with the same numbers, until their MSDU's lifetime runs out, or their
aggregates the agreement's attempts (`AggregateRetry::attempts`), or
their single transmissions the plan's (`RetryPlan::transmissions`), then
dropped. The two counts are a frame's own: a member that leaves the aggregates starts its single
plan at the first stage. They count each failed attempt, one whose RTS nobody answered and one that lost its slot to another
queue of ours too (IEEE Std 802.11-2024, 10.23.2.12.1), and none that the air was denied to. Apart from them a frame says whether it
may have reached a receiver (`Tries`): that alone marks it Retry, so a CTS timeout before its MPDU
and a lost slot leave it as it was. A drop under an agreement moves its
window and owes a BlockAckReq. The debt lies in the window (`TxWindow`), marked by the one
function that moves a window past a
dropped frame, which a settlement, a withdrawal at publication and a key
change (`DataPlane::rehead`) call; the engine writes it. The
end's `RateLesson` is what the peer's rate controller learns from (`RateControl::alone_left`,
`RateControl::aggregate_settled`): an aggregate's at each of its ends, a frame's that goes alone once,
as it leaves, with all its attempts that were on the air. One given up by its plan or its time as its turn
came again teaches there (`Attempt::Dropped`). `DataEvent::AloneSettled` tells each end of a frame alone, and `Ended::cost`
is what the attempt cost.
**What the engine writes itself** is owed by a state of its own, a reply by the receive
agreements and a BlockAckReq by the plane's window, and no controller hears of it; an ADDBA
Request by its controller's `Ask`, and a Null by its `Is`, whose ends they are. An interface
writes one frame at a time, its peers in turn, in a buffer lent for no queue
(`TxPort::lend_block`): the network's loans always leave one an interface (`OWN_BLOCKS`), so neither
waits for the other's. It goes before the data
of its access category, and once it missed behind one chain of that data, so that who answers
nothing holds the others for an attempt and not for a whole plan. The station's wait for the group's
window in best effort, as its data does. A management frame's is voice, a BlockAckReq's its TID's (10.2.3.2). It goes
at the rate and as often as the BSS's facts say (`BssData::own`). It lies as long as it is needed,
an ADDBA Request as an MSDU of its category lives, and it teaches the rates nothing and is charged to no account.

| | ADDBA Response | DELBA | BlockAckReq |
|---|---|---|---|
| is written | while the link's data goes, not on a link that is held or as a key is being written | the same | the same |
| its client sleeps | waits, and the TIM says so; a poll brings it before the data, one a poll | the same | waits for its waking: it is no frame to buffer |
| on a link that protects management frames | under the pairwise key, with a packet number of its data's; it waits for the key | the same | open |
| nobody answers it, its plan spent | is over: who asked asks again | is over | is owed again once the recipient answers any frame, or a data frame of its own is taken |
| it lies with attempts left as the link's data stops to go or its key ends | is owed again | the same | the same |
| it lies and is needed no more: the peer asked anew, the agreement ended, the link did | is withdrawn | the same | the same |

So on a link that rests nothing of the engine's lies: a frame of the controller's, which goes there,
and the frames for other peers find the list free. What was withdrawn is written anew, with a number
of its own. An ADDBA Request does so on a link that rests, and else has its end, by its time too: its
controller waits for one. A Null goes on a link that rests, since it says why: that the station
leaves goes behind all that is on the air, since a frame behind it would say that it is here
(11.2.3.2).

**What a controller commands.** A station's controller gives its engine commands, each with the
one ticket of its kind (`StationTickets`), so one of a kind is on its way at a time. A command is taken in every state of the data, and
from then on it has one end, which brings the ticket back.

| Command | What it does | Its end |
|---|---|---|
| `Frame` | sends an MPDU that the controller encoded in a block of the port, in the clear and without its numbers | `Delivered`, `NotAcknowledged` or `NotSent` with why, and a block for the next |
| `Ask` | from the moment on at which the request may go, its link open and its peer awake, the TID rests: it is lent no buffer. As the port holds nothing of it the engine writes the ADDBA Request, which names the number that is the TID's next then | the Request's |
| `Agreement` | the TID rests no more, with a window from that number or with none. It is said at every end of a negotiation | at once |
| `Idles` | keeps when the link had data last and when the group's frames were over last | as the link had none for so long and none waits; or as a frame to the group said that no more follows, or its time came; or the link is over. A beacon, our own Nulls and a frame to the group are no data, and a frame to the group counts that is dropped for its key |
| `Watch` | watches the TIDs that it names | as there is something to say (`Watched`): data was laid for some that have no agreement, and a request may go; agreements had no BlockAck for as long as each may be idle; or the link is over |
| `Link` | makes the link, held, or gives a made one the network's other rules of the air (`BssData`) | at once |
| `Rest` | nothing of the station's goes on its channel: the link's data, the controller's frames, what the engine writes | at once |
| `Quiet` | the network is silent in the interval that it names next, or in none that is known, and in nothing that was said before | at once |
| `Release` | the link's data goes: now, or as the access point shows that it has our Message 4; or a `Rest` is over, and nothing else (`LetGo`) | as the link is open, whatever opened it, or over. The wait lies with the link, and the command keeps none of its own |
| `Unlink` | ends the link | once none of its keys is installed or being written |
| `Receive` | sets the interface's receive rule, and how its data is protected, both ways | at once |
| `He` | sets the interface's HE state | at once |
| `Is` | the station leaves, or is back: the engine writes the Null that says so, and the link's data rests from the first word to the second, whatever becomes of either Null | the Null's |
| `Stop` | lets a frame given before go, by its time at the latest; then ends the rule and the link, and withdraws what the engine owed | behind every other end, once the interface has no rule, no link, no key and nothing in the port or on the air |

- **A key and a link's facts cross in a place** of the composition, a static whose handle goes with
  the command (`KeyRoom`, `GroupRoom`, `LinkRoom`): no key and no block of facts lies in a lane. The
  engine erases a key as it wrote it, and the place comes back empty with the end.
- **A frame brings its keys** (`GivenFrame::behind`, `GivenFrame::then`): those that go before it are
  written first, and it is laid once they are; those that follow it (`Then::Keys`) are written once it
  is delivered. `Then::Release` lets the link's data go at its delivery, and `Then::Unlink` ends the
  link behind it however it ends, the link's data resting from its taking on. The frame's end is told
  behind all of that. Of a frame that is not laid the keys before it are written all the same, and
  those after it are not. `Engine::follows` does what waited for the air; a pump asks it behind each
  section.

- **A frame says what it is** (`FrameClass`), who seals it, its rate and how often it goes, and
  until when (`FrameOrder`). Of the class follow its access category, its answer and whose numbers
  it takes: EAPOL for a peer with QoS is Data of its TID, lies behind that TID's, goes alone and
  moves the TID's window as an MSDU does; every other frame takes the interface's own space.
- **EAPOL to a peer without QoS lies behind all of its data**, whatever its priority: the peer has
  one counter for the packet numbers of both (IEEE Std 802.11-2024, 12.5.2.4.4). In a list of its own
  it would pass data with lower numbers, which the peer then drops.
- **A frame goes on a held link**, EAPOL behind its TID too, once no data waits before it: no data
  goes with it. It says itself whether it is protected, also on a link that is.
- **Protected management frames of both writers go by one list**, so their packet numbers rise as
  they go: their receiver has one counter for all.
- **A frame ends by its own time**, which `Engine::deadline` names while it waits, wherever it lies:
  on a held link, behind a shut gate and behind data that waits. `Engine::due` withdraws it. From
  behind data it cannot be withdrawn: it is given up there, its end is told, and its buffer is free
  as the data before it went. So whoever waits for a frame's end waits no longer than its `until`,
  a station that leaves among them. `Ask` rests with a held link, and its end with it, since only
  the link's end is waited for without a release; `Agreement` ends at once.
- **A link's end** ends what waits of it. A frame on the air is told as its chain ends, after the
  link too.
- **What a watch says is so as it is read**: that a TID wants an agreement is a bit a TID, set as its data is
  laid without one and cleared as one begins; since when an agreement is idle lies with its window, and is
  read as the first of them may be idle for too long. Both are looked at once a pass.
- **The block for the next frame** is kept from the network's loans from a frame's end on.
- EAPOL that went between a Request and its answer is behind the window that the answer opens: the
  peer is owed a BlockAckReq past it.

**An access point's controller commands by four lanes** (`engine::access_point`,
`AccessPointCommanded`), since it has many clients. A command is taken and ends as a station's.

| Lane | Its tickets | Commands |
|---|---|---|
| the BSS's | one of its start, one of its stop, one of its protection, one of its switch, one of its group's key, one that it closes, and `GIVEN_FRAMES` of frames | `Start` sets the receive rule, links the group, installs its key and starts the TSF, by which the beacons go; `Protection` gives the protection that the members ask for; `Switch` announces another channel and the instant of the move; `GroupKey` changes the key of the group's frames and ends once none goes under the last one; `Closes` has nothing of the controller's wait for a client that sleeps any more; `Frame` sends a frame to a client or to an address without one; `Stop` lets the frames given before go, by their time at the latest, and leaves the interface empty, its TSF stopped |
| the clients' | one a client | `Link`, held; `Release`; `Agreement`, as a station's; `Unlink`, whose end is told once no key is left; `Reads`, which ends in the same pass with when the client was last heard and the last packet number of the group's key |
| the questions' | one a client | a `Question`, whose end is what its frame came to: an SA Query Request, the ADDBA Request that a station's `Ask` is, or the DELBA that ends an agreement of ours |
| the watches' | one a client | the `Watch` of a station, of this client's TIDs |

- **A question waits for a client that sleeps** until its time. An SA Query Request and a DELBA are said by the
  beacon and brought by a poll. An ADDBA Request serves nobody that sleeps: it waits for the waking, and until then
  its TID's data goes, by polls too.
- **A frame of EAPOL waits for a client that sleeps** as its data does, for it is an MSDU and lies among them: the beacon
  says so, and a poll or the waking brings it (IEEE Std 802.11-2024, 11.2.3.6). The controller says nothing of that and
  gives the time alone, by which the frame ends; its block waits with it, and is not taken for the network's want of
  buffers. On a link that is held it goes: a handshake is what opens that.
- **A management frame waits for a client that sleeps** too: a Deauthentication, a Disassociation and an Action are
  bufferable (11.2.2). All clients share one list of such frames in the port, so it waits unlaid in its own place, with its
  block, draws no number and holds up nobody's. The beacon says so; a poll brings it before the data, and the waking does, or
  the client's own request to be taken in, for who asks that listens for the answer. Its time ends it, which the deadline
  has. The link's data rests as a farewell goes and not as it is taken, so the second of two goes at once behind the first,
  which says by More Data that it comes.
- **A network that closes waits for nobody** (`Closes`): what waits goes at the word, and nothing is kept from then on. The
  data that is kept stays so until its link ends. The next start keeps again.
- **A frame has a place, and not its client**: the controller has as many tickets of frames as blocks,
  so two clients' frames lie beside each other, and each ends by its own fate and its own time. One
  that is over behind another in the interface's list is given up there, as behind data.
- **The question waits in its client's place** (`Kept::query`) as a reply of a receive agreement does:
  a client that sleeps hears of it by the TIM, and a poll or its waking brings it. It has a ticket of
  its own, so that the client's link may end, or a farewell go, while it waits.
- **A role has its own number of lines** for its controller's frames (`Commanding::Given`): a station's
  one, an access point's `GIVEN_FRAMES`.
- **A farewell of two frames** rests the link's data from the first on (`Then::Farewell`,
  `Then::Unlink`).
- **What a BSS is made of stays in the place in which it came** (`BssFacts`) and is read there: it
  comes back with the stop's end, or with the start's when that is refused (`Starts::Refused`). The
  group's key crosses in a place of its own, which the start's end brings back erased, and so does each later
  one (`BssCommand::GroupKey`).
- **The group's key changes between two frames.** The one before leaves as the group's last frame under it is off
  the air, and the next is written in its slot: one is enough, for an access point only sends under it. What is laid stays
  and draws its number under the next key, as it is published. A key of a BSS that stops, of an open one or of stopped
  data does not go, and its place comes back erased.
- **The group's frames go behind the beacon that announced them**, once the beacon went, before any
  frame of a client.
- The stop's end is told behind every end of the four lanes. No other order holds between two lanes.

**A frame waits behind its own peer's of its own TID alone.** So:

- the frames of a link that is held, or of a client that sleeps, stay in their lists, and
  every other's go past them;
- a link's end takes all its waiting frames at once, also while its chain is
  on the air. The next link's frames may lie in the same list behind that
  chain: its settlement takes the chain's frames alone;
- a TID that is named waits for its own list alone: its number is there once
  that list is empty, whatever its category has on the air.

**When no buffer is free**, an access point takes one from the client that is
held or sleeps longest: the oldest frame of the lowest access category it has laid
(`DataLoss::HeldTooLong`). While a poll of it is open the queue that answers gives none, and its
others do: the answer may wait for a buffer itself. A client that carries gets its buffer so, and never
at the price of another that carries. A sleeper gives one frame for one MSDU that is known to
wait: the buffers a turn lends beside it, for what may wait too, are free ones alone. The
window of the frame's TID moves past it, and its recipient is owed a BlockAckReq. So none is
taken of a TID whose chain is on the air, which carries older ones: its end asks again. An access point may drop what it
buffers when it has no buffers (IEEE Std 802.11-2024, 11.2.3.6, k)). The
Listen Interval bounds a drop for age (11.2.3.10), and nothing here is dropped
for its age: the time of a hold or a sleep only says whose turn it is. An MSDU's lifetime
is another cause, as there: it is read when a frame is published, so not while
its client's data waits.

What the client sees of it is less data than it was told of, or none. Whether
data waits for a client (for the TIM) is read from the
lists, the buffers being written and the network's bits at each asking and kept nowhere, so its bit goes out with
its last frame; a client that still found the bit set and polls gets what is
left.

A chain of an ended link settles by releasing every frame, without moving
any window or teaching rate selection.

The data's stop, as a link's end, withdraws every frame that waits, each left
behind; a chain still on the air settles as it ends. The
radio's stop ends one that is out then (its outcome `Indeterminate`,
`Aborted`), and at the radio's stop the engine settles it, its frames
lost with their fate unknown (`DataLoss::Indeterminate`), and withdraws
what rests behind it, so every frame laid is accounted for once.

The plane over the product's book of buffers is tested with the book
(`tests/plane.rs` of `oer-protocols-ieee80211-transmit-book`),
which knows both.

**What goes ahead of a chain** the upper MAC's `ProtectionPolicy` selects by the protection of the
interface's BSS and the interface's dot11RTSThreshold (`InterfacePolicy::rts`, the image's value), for
the data of a peer, a group's, and what the engine writes itself. It is settled as the port starts the
chain (`Publish::protection`): where the network names a threshold of time, an RTS goes ahead of an
exchange (the PPDU, a SIFS and the response) that lasts as long or longer (IEEE Std 802.11-2024,
26.2.1), and otherwise ahead of a PSDU longer than dot11RTSThreshold, an aggregate's too (10.3.5); how
long an aggregate is and lasts is known once its last frame joined. The response is taken at the rate that
the network's basic rates give it (10.6.6.5.2). The aggregate's bound in a
TXOP keeps room for the longest exchange that may go ahead of it. Behind a control frame at a DSSS
or CCK rate nothing goes wider than 20 MHz, so the rates are asked again at that width.
