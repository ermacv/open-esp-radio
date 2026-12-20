# IEEE 802.11 port contract

`oer-protocols-ieee80211-contracts-port` declares the radio port between
portable Wi-Fi MAC logic and the backend that puts frames on the air, as
[the architecture](../../../../docs/architecture.md#radio-ports) describes
it. It holds only the interaction with the peripheral and the
representation of the data that crosses it: rights, outcomes and facts.
Wire codecs live in `oer-protocols-ieee80211-wire`, policy in the cores
above the port, vendor records in `oer-chips-family-radio-ieee80211-policy`
and chip models in the chip's MAC; no normal dependency of the port reaches
an ieee80211 core (`oer-tools-test-layers`). It is sans-IO: it declares the
port and its values and never waits on it. No call of the port returns an
error.

The port is the owner of its hardware in the sense of RAII: what an
operation sets up, its opposite takes down, and a stop returns the port to
its state before the start. The hardware's anomalies reach the cores as one
indication with no payload, "the port needs a stop"
(`Facts::needs_stop`), which the installation machine
(`oer-protocols-ieee80211-core-installation`) answers with the stop it has.

## The port's parts

The contract is cut by plane, so that a core is bound on what it uses:

| Part | Module | What it holds |
| --- | --- | --- |
| `PortBase` | `life` | the types alone: `Caps`, `Layout` |
| `RadioPort` | `life` | the radio's life, its channel and its rates |
| `TransmitPort` | `data` | the chains, their places' primitives and the gate |
| `ReceivePort` | `receive` | receive as a round |
| `LinkCommands` | `data` | a link's writes: pairwise keys, agreements |
| `ControlCommands` | `data` | the controller's writes: group keys, the receive rule, values; the clock's sample |
| `PortWake` | `data` | the facts and the deadline |

Each part but `PortBase` stands on `PortBase` alone and on no other part.
`DataPlane` (transmit, receive and a link's commands) and `Port` (every
part) are sums by blanket implementation: a port implements the parts and
never a sum, and no part forwards to another. A place takes the transmit
part, so a port with receive alone cannot reach it
(`tests/ui/place_needs_transmit.rs`).

## Rights

Every right of an installation is a value branded by the installation
(`'id`) and made only by the contract, from the port's `PortKey`; a key
comes only from an installation's mint (`PortPools`, through
`oer-protocols-radio-port`'s `Mint`), with the radio stopped, the stop's
right, the rights of the installation's layout (the radio's and each
interface's, [Interfaces](#interfaces)) and the installation's closed gate
(`Install`). A transition consumes the right it takes and returns the next,
so a call with a spent, a stale or a foreign right cannot be written
(`tests/ui/forged_right.rs`, E0451). The one door around the key is
`life::forge`, which exists only with the `test-support` feature; no normal
or build dependency turns that on (`oer-tools-test-layers`,
`a_right_is_forged_only_by_tests`).

| Right | Made by | Held by | Taken by |
| --- | --- | --- | --- |
| `Stopped` | the install, a confirmed stop, a failed start | the installation machine | `start`, `retire` |
| `Starting`, `Retuning`, `Stopping` | `start`, `retune`, `stop` | the machine | their polls |
| `RetuneFailed` | a failed retune (`RetuneFailure`, the retune poll's error) | the machine | `stop` |
| `Running` | a confirmed start or retune | the machine | `retune`, `stop` |
| `StopRight` | the install | the machine, lent to a stop | `release` |
| `Retired` | `retire`, with `Stopped` and `MemoryWhole` (`UnitsHome` and the transmit memory's `Whole`) | the machine | `release` |
| `GateClosed` | the install; the gate's closing (`ClosingGate::poll`); the gate's rest (`TransmitGate::rest`) | the radio's controller; the machine from a retune's request to the retune's end or stop | `ShutGate::open`; a retune's request |
| `GateOpen` | `ShutGate::open` | the gate's place (`TransmitGate`), open or closing; lent to a publication | the gate's closing |
| `Queue<'id>`, `LongChain<'id, M, SLOTS>` (the radio's) | the install; the places' reunions (`QueuePlaces::into_queues`, `LongPlace::into_chain`), for a test | the engine in their places (`QueuePlaces`, `LongPlace`), built once for the installation's life | `QueuePlaces::closed`, `LongPlace::new` |
| `QueuesClosed<'id>` (the queues' places closed) | `QueuePlaces::closed`, `QueuePlaces::close` | the engine, while its data is stopped | `QueuePlaces::open`, `QueuePlaces::into_queues` |
| a queue's idle, busy and ended rights (`TransmitPort::QueueIdle`, `QueueBusy`, `QueueEnded`: the port's) | the opening (`DataPlanePort::lend`) and each queue primitive, the successor of the right it was lent | a queue's place | lent by `&` to the next primitive; `DataPlanePort::close`, which answers the port's `Closing` |
| `QueuePlace`, `LongPlace` (the places) | the engine builds them from the rights | the engine, lending them by `&mut` | their proofs' transitions |
| `PairwiseSlot<'id, I>`, `GroupSlot<'id, I>`, `AgreementSlot<'id, I>`, `ReceiveOff<'id, I>` and their installed or set forms (an interface's) | the install (empty, off); the write that installs, adds, sets or removes them | their places (`KeyPlace`, `GroupPlace`, `AgreementPlace`, `RulePlace`) | the places' transitions |

## Interfaces

An installation runs a closed set of interfaces of the product:

| | Address | Receive rule | Keys | TSF | Agreements |
| --- | --- | --- | --- | --- | --- |
| station | its own | its BSS | one pairwise, its group keys | the access point's, followed | its access point's |
| access point | its own, its BSSID | its BSS | one pairwise a client, its group keys | its own | its clients' |

What differs between two interfaces of different roles is counts: pairwise
key places, group key places, agreements' places. So the rights are two
kinds of bundle:

| The radio's, once (`RadioRights`) | An interface's (`InterfaceRights<'id, I, PAIRWISE, GROUPS, AGREEMENTS>`) |
| --- | --- |
| the long chains of `SLOTS` descriptors, an aggregate's, a closed set (`LongChains`: none, `(First,)` or `(First, Second)`) | `PAIRWISE` pairwise key places: one for a station, one a client for an access point |
| four queues, each with its chain of one (`Queue`) | |
| | its group key slots |
| | its receive agreements' slots |
| | its receive rule's right, off (`ReceiveOff`) |

The life, the channel, the gate and the receive ring are the radio's and
have no place in a bundle.

**An interface is a type.** Every right of an interface carries its role
`I: InterfaceRole` (sealed: `Station`, `AccessPoint`), its index the
interface's own; a command and its held and end values carry it too. A
port reads the hardware's selector from the type: a chain's interface is
its link's (`TransmitPort::Link<I>`, `open::<I>`), so a publication names its
interface with no argument. A right or a link of one interface does not
build in another's call (`tests/ui/foreign_interface_link.rs`,
`tests/ui/foreign_interface_key.rs`).
An installation has at most one interface of a role.

**The layout** is a tuple of one or two interface layouts
(`InterfaceLayout<I, PAIRWISE, GROUPS, AGREEMENTS>`) with the radio's
long chains (`RadioLayout<S, SLOTS, M>`): its mint
gives `(RadioRights, the bundle)` for one interface and
`(RadioRights, (the bundles))` for two, and its one check, evaluated
where it is named, refuses two members of one role
(`tests/ui/one_interface_a_role.rs`). A port serves the layouts its
`PortBase` is implemented for (`PortBase::Layout`); a layout it does not
serve does not build.

**The receive rule is a right.** An interface's bundle holds
`ReceiveOff<'id, I>`. `ReceiveCommand::Set` gives the port the interface's
own address and its role's rule (`I::Receive<K>`: `StationReceive`,
`AccessPointReceive`) and ends `Receiving<'id, I>`; `Change` takes and gives
back `Receiving`; `End` takes `Receiving` and ends `ReceiveOff`. As a key's
command, its end always returns the right, set or off: a setting that
expires ends off, the hardware as before it; a change that expires ends off,
the port having cleared the address and the rule. Receiving nothing is the
right off, no value of a rule.

**Who holds what.** An engine has one interface: its form builds every
place from the radio's bundle and its interface's once, where the engine
lives, and holds them for the installation's life. The data's start lends
the opening's idle queue rights to the queues' places
(`QueuePlaces::open`, which takes the proof `QueuesClosed`); the data's
stop answers at once: each queue's place closes in place and gives its
right, as it holds it, to `DataPlanePort::close` (a closed place gives
none: `ByCategory<Option<QueueRightOf>>`), and answers `QueuesClosed`
again. A frame still on the air at the stop is the port's: its body stays
in the port's chain, for the radio's stop. At the radio's stop each place
writes its rest in place by the radio's `Stopped`, lent
(`rest(&Stopped)`, which each place has): a long chain's place idle, a
key's, a group's, an agreement's and the rule's places empty, the gate
shut. A place at rest writes only its own state.

## The radio's life

`RadioPort` (module `life`): `start(stopped, channel, now)` and
`poll_start`, `retune(running, channel, &gate, now)` and
`poll_retune`, `stop(&mut StopRight, from)` and `poll_stop`,
`poll_units_home`, `retire(stopped, memory)` and
`release(retired, right)`. The two polls answer `Result`: a start that
fails is its error, `StartFailed` (the radio stopped and its
`StartFailure`); a retune that fails is its error, `RetuneFailure` (the
radio opened and untuned, `RetuneFailed`, and its cause), which only a stop
leaves. A stop always ends in `Stopped`, with what the hardware held of
every interface ended: its pairwise and group keys, its receive agreements
and its receive rule cleared, the gate shut and what was on the air ended.
The data's stop writes none of these ends: each place writes its rest by
the radio's `Stopped`. A retune is begun under the
installation's closed gate, which the machine holds from the request and
lends by reference to the port's retune. There is no restart and no
reinstall: a port is installed once.

## The data path

`TransmitPort` (module `data`) holds the chains and the gate;
`PortWake` the facts and the deadline (`poll_facts`, `deadline`);
`ControlCommands` the clock's sample (`sample_clock`). The rates the port
sends and aggregates at, checked once and branded by the installation, are
the radio's (`RadioPort::rate` gives a `PortRate`, `RadioPort::ampdu_rate`
an `AmpduRate`).

**A chain is a place, filled and published once.** The radio's bundle
holds its long chains of `SLOTS` descriptors, an aggregate's, a closed set
whose rights carry their markers as types (`LongChain<'id, First, SLOTS>`,
`LongChain<'id, Second, SLOTS>`), and four queues, each with its chain of
one descriptor (`Queue<'id>`): a free queue always has its chain. A port
keeps a chain's storage in a value of the set's own type
(`Buffers<T, S>`), and a chain reaches its own by its type
(`ChainOf::buffer`): a long chain by its marker, a chain of one by its
queue's category, with no index, no lookup that can fail and no answer
that it is absent; a marker the set has not reaches nothing
(`tests/ui/a_chain_reaches_its_own_buffer.rs`).

**A chain is reached through its place.** A queue's place
(`QueuePlace<'id, T>`, four of them in `QueuePlaces`, one a category
through a total match) is free with its queue, its chain of one on the air
(with `T`, what its holder keeps of that frame), or carried by a long chain
on the air; a long chain's place (`LongPlace<'id, M, SLOTS>`) is idle, open
with its frames, or on the air. A holder lends a place by `&mut`; `state()`
answers the proof of the state it is in, borrowing the place
(`QueueNow::{Free, One, Carried}`, `LongNow::{Idle, Open, OnAir}`), and a
transition is the proof's method, which calls the port's sealed primitive
(`TransmitPort::open_chain`, `place_frame`, `write_frame`, `publish_one`,
`publish_long`, `ended_one`, `ended_long`, `settle_one`, `settle_chain`,
`withdraw_chain`, each taking `Sealed`) and writes the place's next state.
No holder takes a right out of a place: a place's state is private
(`tests/ui/a_queue_stays_in_its_place.rs`), and the contract, which alone
builds a right, writes the next state from the last. The port's own
rights of a queue (idle, busy, ended) stay in the place: a primitive is lent
the right by reference and answers its successor, which the place writes
over it, so a port keeps no record of a queue's state. The engine builds the
places from the radio's bundle and the opening's idle rights
(`DataPlanePort::lend`) at the data's start and gives the rights back at its
stop: `QueuePlaces::close` gives every queue's right, as its place holds
it, to `DataPlanePort::close`, which cannot refuse and answers what the
radio's stop takes (`RadioPort::Closing`). A queue's place is free, busy,
ended or closed (`QueueIs::Closed`): closed from the data's stop to its
next start. A long chain's place rests idle at the radio's stop
(`LongPlace::rest`).

`IdleLong::open::<I>` opens an idle long chain for the link of the
interface `I` (which carries its key) and a TID; `OpenLong::place` gives the
next frame's `FramePlace`, or `Complete` when the chain's descriptors are
full, the one answer of the path that is not an outcome. `FramePlace::write` takes the
MSDU's memory by its handle, in place, and lends the headroom in front of
the body (`HEADROOM`: a QoS data header of three addresses, the CCMP header
and LLC/SNAP, 42 octets, rounded up to the body's word alignment, 44) for
the engine to write the MPDU's front flush against the body; `HeaderLen`
says where the MPDU begins. The headroom holds what the network wrote
there: a data MSDU's Ethernet header is its last 14 octets.

**A transmit slot is the port's memory around a body.** A port states two
numbers of its transmit memory: `TransmitPort::TX_FRONT`, the octets it needs
in front of the headroom (what its hardware reads before the MPDU), and
`TransmitPort::TX_BEHIND`, the octets behind a body and its MIC's room
whatever the cipher (what its hardware appends: an FCS). The MIC's room is
the contract's one constant, `MIC_ROOM`: the longest MIC of the ciphers it
carries (CCMP's 8). Nothing above the port writes the port's octets.
`tx_slot::<P>(body)` is a slot's length for a body of `body` octets; the
body's length is not the contract's number but the slots' owner's. The
owner names its slot in a const item, `TxSlotOf::<P, BODY, LEN>::SLOT`, built
by `TxSlot::new`, which refuses (`TxSlotRefused`) a body that would not lie
on a word (the network writes an IP datagram there and reads its header in
words), a slot shorter than `tx_slot` and a body whose longest MPDU (the
engine's longest front, 42, and the body) is longer than the capability's
`max_mpdu_length`, which counts the MPDU without its MIC and FCS (IEEE Std
802.11-2020, 9.2.3, 12.5.3.2); the headroom holds each role's longest front
by the role's own const check. A geometry it refuses does not build.

**A chain's kind says how it goes and how it ends** (`ChainKind::{How,
End}`). A queue's chain of one goes as one MPDU of a kind (`OnePpdu`:
`Acked(plan)`, an individual frame acknowledged by its plan; `NoAck` and
`Group`, which solicit nothing, with their checked headers (`SizedFrame`);
`BlockAckRequest`, which solicits a BlockAck, with the fields its response
follows from), and its end is a single's outcome. `FreeQueue::send` writes
its one frame (`OneFrame`) and publishes it: a free chain of one takes its
one frame, so nothing is refused; `OneOnAir::ended` reads the end in place,
pulled, and `OneOnAir::settle` sends its body up and frees the queue. A
long chain goes as one MPDU or an aggregate (`LongPpdu::Single(plan)` its
first frame; `LongPpdu::Aggregate` the longest prefix of its frames the
rate admits, the per-rate length and the TXOP's airtime, as an A-MPDU at
the recipient's spacing behind the protection, a prefix of one frame alone
by its `alone`), and its end is an `ArenaOutcome`, `Single` or `Aggregate`.
`OpenLong::publish(free_queue, …)` takes the queue's proof that it is free
and leaves its place carried; `LongOnAir::ended` reads the end in place,
pulled (`Ended`: the outcome, the frames sent and those acknowledged), and
`LongOnAir::settle(…, &mut QueuePlaces)` keeps the frames the engine names
for a retry, sends every other body up and writes the queue's place free
(`LongSettled::Kept` or `Idle`); `OpenLong::withdraw` sends a chain's bodies
up. Nothing is refused; the frames that did not go stay in their places
with no attempt spent. **A queue carries one chain:** a publication needs
the queue's proof that it is free, which borrows its place, so two at once
cannot be written (`tests/ui/publish_on_a_busy_queue.rs`, E0499). The
transmit section's order is the end, the settlement, the other chain
published at once when the end allows it, then `serve`, which tells the
TBTT (`PortSink`).

**A frame the role writes** (management, EAPOL, Null, a beacon, a
BlockAckReq) lies in a block of the role's above the port, of the same
geometry as the network's (`TxSlot`): it goes in a queue's chain of one by
its memory's handle (`FreeQueue::send`), its header written into the
headroom, and comes up at its settlement, as a body does. The port holds descriptors and no
frame's memory.

**The transmit memory circulates.** Its buffers are an installation's,
one circulation a brand (`oer_portable_hand_over::Circulation`): the
network holds the free ones by their tickets and sends each down with its
body, the data plane receives it, and the port sends a body up by the
latch's raiser it was given, by the body's handle: at a settlement, at a
withdrawal, inside the radio's stop for every body its chains held, and
by `TransmitPort::home` for a body never written into a place. No call
above the port gives a body up. A release tells the binding to end (the
installation machine's `Tell::EndBinding`): it sends nothing down from
then on and takes up every buffer; once all are back it reunites the
circulation, and the retirement takes `MemoryWhole`, the network's units
home and the circulation's `Whole`.

**A slot's write answers at once.** A slot's right lies in its place
(module `data::slots`) for the place's life: a pairwise key's
(`KeyPlace`), a group key's (`GroupPlace`), a receive agreement's
(`AgreementPlace`) and an interface's receive rule (`RulePlace`). Its state
is read as a proof that borrows the place (`KeyNow::{Empty, Installed}`,
`GroupNow`, `AgreementNow::{Free, Live}`, `RuleNow::{Off, Set}`), and a
write is the proof's method: it lends the slot's right to the port's
sealed write (`LinkCommands::install_pairwise`, `remove_pairwise`,
`add_agreement`, `end_agreement`; `ControlCommands::install_group`,
`replace_group`, `select_group`, `remove_group`, `set_receive`,
`change_receive`, `end_receive`), which answers at once, and writes the
successor in the place. Nothing of a slot is begun and polled, and no
right leaves its place (`tests/ui/a_key_write_is_the_places.rs`). When a
write runs is its holder's order: the engine writes a link's key only
while nothing written under the installed key is on the air. Values
(EDCA, the BSS color, HE) are written by `set_values`; a stop leaves them
as they were before the start, as it leaves every key place empty and
every receive rule off: the radio's stop is the end of what a run wrote,
and nothing of it is told or taken down by the run's controller.

**The gate is a place** (`TransmitGate`): shut (the radio's controller
holds the closed gate), open, or closing. `ShutGate::open` takes the
closed gate the controller lends; `OpenGate::begin_close` begins its
closing, and `ClosingGate::poll` gives the closed gate back to the
controller once what is on the air ended: the data plane's one operation
that is begun and polled. A closing gate is not closed again
(the datapath's
`tests/ui/close_of_a_closing_gate.rs`).

## Receive as a round

`ReceivePort` (module `receive`) gives a round's primitives, each sealed
(`Sealed`, which only this crate makes: `tests/ui/sealed_round.rs`), and
`Round` is the contract's: it borrows the port, opens once
(`round_open`), services the ring once at its first `staged`, hands each
staged unit in ring order (`Unit::view`, `Unit::take`), names a taken unit
by its `UnitHandle` (`Round::unit`, `Round::lend`, `Round::release`) and
returns at its close every unit not taken (`round_close`), with what comes
next (`Rest`). A unit stays in the port's staging place from the ring's
service to its return and is read in place: its `RxHead`, classified once
at its staging, is a data or a management frame's decoded `RxHeader`, or a
control frame's Frame Control (a BlockAckReq), whose reader parses its
bytes; a frame that is neither is counted and goes back to the ring at its
staging, as a frame the air damaged.

## Vocabulary

The PHY and channel values come from
[`oer-protocols-ieee80211-wire`](../../wire/src/phy.rs): `Channel` and
`PhyRate`. A port's limits are its capabilities (`LowerMacCapabilities`,
`AmpduCapabilities` with its per-rate `AmpduLengthTable`), and a value
outside them has no checked type (`SupportedChannel`, `MpduLength`,
`SupportedBlockAck`, `SupportedEdca`). A publication's description is a
`OnePpdu` or a `LongPpdu`, by its chain's kind, a header a
`HeaderSpec` checked into a `SizedFrame`; outcomes are `SingleOutcome` and
`AggregateOutcome`.
`RxEvidence` and `RxCryptoStatus` describe receive provenance. The values a
backend and the layers above it share are in `contract`
(`MacServiceCapabilities`, `MacRxMetadata`, `MacTxStatus`), a VIF's EDCA
table is an `EdcaParameterSet`, the monitor boundary (`monitor`) carries
the tap point, the channel context, the observed frame and the injection
request. The access point's receive rules, TSF control and beacon timing
(`access_point`, `extensions`, `tsf`) stay for the access point's port.

## Implementers

The host model in `oer-protocols-ieee80211-testing-model` implements the
port (`ModelPort`) for the layouts it serves (`Served`: a station alone, an
access point alone) and runs the shared conformance suite
(`oer-protocols-ieee80211-testing-conformance`). No chip implements this
contract yet: the S31 backend has no port.
