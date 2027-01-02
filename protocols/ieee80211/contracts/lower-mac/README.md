# The contract with a lower MAC

`oer-protocols-ieee80211-contracts-lower-mac` is what portable Wi-Fi MAC logic
and the backend that puts frames on the air agree on; its trait is the port, as
[the architecture](../../../../docs/architecture.md#radio-contracts) describes
it. It holds only the interaction with the peripheral and the
representation of the data that crosses it: rights, outcomes and facts.
Wire codecs live in `oer-protocols-ieee80211-wire`, policy in the cores
above the port, vendor records in `oer-soc-espressif-family-radio-ieee80211-policy`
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
| `RadioPort` | `life` | the radio's life |
| `PortRates` | `life` | the channel the port runs on, and its mint for one call: the rates it sends and aggregates at there (`OnChannel`) |
| `TxTypes`, `TxPort` | `transmit` | the transmit side: the frames laid, published, settled, withdrawn and written again under another key |
| `GatePort` | `data` | the gate |
| `ReceivePort` | `receive` | receive as a round, and how many units may land in front of it (`RING`) |
| `LinkCommands` | `data` | a link's writes: pairwise and group keys, agreements |
| `ControlCommands` | `data` | the controller's writes: the receive rule, values |
| `PortWake` | `data` | the facts and the deadline |

Each part but `PortBase` and the transmit side stands on `PortBase` alone
and on no other part; the transmit side stands on its types alone
(`TxTypes`). `DataPlanePort` (the gate, the transmit side's types, receive
and both kinds of commands) and `Port` (every part) are sums by
blanket implementation: a port implements the parts and never a sum, and
no part forwards to another. The radio's life is not in the data plane's: whoever
runs the data asks the life nothing, and what a port aggregates is a constant of
its capabilities (`LowerMacCapabilities::ampdu`). A part is here once somebody calls it:
the station's TBTT and TSF and the radio clock's reading come with their readers.

## Rights

Every right of an installation is a value branded by the installation
(`'id`) and made only by the contract, from the port's `PortKey`; a key
comes only from an installation's mint (`PortPools`, through
`oer-protocols-radio-contracts-installation`'s `Mint`), with the radio stopped, the stop's
right, the rights of the installation's layout (the radio's and each
interface's, [Interfaces](#interfaces)) and the gate's one place, shut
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
| `Closing`, `Waking` | `sleep`, `wake` | the machine | their polls, `stop` |
| `Asleep` | a confirmed sleep | the machine | `wake`, `stop` |
| `RetuneFailed` | a failed retune, sleep or waking (`RetuneFailure`, the error of their polls) | the machine | `stop` |
| `Running` | a confirmed start, retune or waking | the machine | `retune`, `sleep`, `stop`; lent to `ShutGate::open` and to what makes the data flow |
| `StopRight` | the install | the machine, lent to a stop | `release` |
| `Retired` | `retire`, with `Stopped` and `UnitsHome` | the machine | the engine's end, `TransmitGate::rooms_home` |
| `RoomsHome` | the installation's one gate, which its engine holds, of `Retired` | who releases | `release` |
| `Released` | `release`, with `RoomsHome` and `StopRight` | the controller, with the release's end | the end of the installation's scope (`branded`) |
| `PairwiseSlot<'id, I>`, `GroupSlot<'id, I>`, `AgreementSlot<'id, I>`, `ReceiveOff<'id, I>` and their installed or set forms (an interface's) | the install (empty, off); the write that installs, adds, sets or removes them | their places (`KeyPlace`, `GroupPlace`, `AgreementPlace`, `RulePlace`) | the places' transitions |

## Interfaces

An installation runs a closed set of interfaces of the product:

| | Address | Receive rule | Keys | TSF | Agreements |
| --- | --- | --- | --- | --- | --- |
| station | its own | its BSS | one pairwise, its group keys | the access point's, followed | its access point's |
| access point | its own, its BSSID | its BSS | one pairwise a client, its group keys | its own | its clients' |

What differs between two interfaces of different roles is counts:
pairwise key places, group key places, agreements' places. An interface's
rights are one bundle (`InterfaceRights<'id, I, PAIRWISE, GROUPS,
AGREEMENTS>`): `PAIRWISE` pairwise key places (one for a station, one a
client for an access point), its group key slots, its receive agreements'
slots, its receive rule's right, off (`ReceiveOff`), and an access point's TSF, stopped
(`TsfStopped`).

**The access point's TSF** counts from its start (`ControlCommands::start_tsf`), which answers the
instant of its zero on the clock of the engine's instants, read by the port right behind the
write: a beacon is due by that instant and the count of its interval, and nobody reads the TSF.
Its place is a sum (`TsfPlace`: stopped, or running since an instant). `stop_tsf` stops it, and so
does the radio's stop, by a write of its own where the TSF lies outside what the stop resets: the
place rests by `Stopped` with no write (`TsfPlace::rest`).

The life, the channel, the gate, the transmit side and the receive ring
are the radio's and have no place in a bundle.

**An interface is a type.** Every right of an interface carries its role
`I: InterfaceRole` (sealed: `Station`, `AccessPoint`), its index the
interface's own; a command and its held and end values carry it too. A
port reads the hardware's selector from the type: a chain's interface is
the one its frames were laid for (`TxPort::lay::<I>`). A right of one interface does not
build in another's place (`tests/ui/foreign_interface_key.rs`).
An installation has at most one interface of a role.

**The layout** is a tuple of one or two interface layouts
(`InterfaceLayout<I, PAIRWISE, GROUPS, AGREEMENTS>`), named
`RadioLayout<M>`: its mint gives the bundle for one interface and a tuple
of the bundles for two, and its one check, evaluated
where it is named, refuses two members of one role
(`tests/ui/one_interface_a_role.rs`). A port serves the layouts its
`PortBase` is implemented for (`PortBase::Layout`); a layout it does not
serve does not build. What a layout has of each kind is a constant (`Layout::COUNTS`, a count of
places by role), so a port whose hardware has tables of a fixed length refuses at its build a
layout that does not fit them.

**The receive rule is a right.** An interface's bundle holds
`ReceiveOff<'id, I>`. `RuleOff::set` gives the port the interface's own address, its role's rule
(`I::Receive<K>`: `StationReceive`, `AccessPointReceive`) and what is done with the interface's
protected frames (`InterfaceProtection`); `RuleSet::change` gives the last two anew, and
`RuleSet::end` ends the address and the rule. The protection ends with them, or, where a key of the
interface is still installed, as its last key goes: then the hardware is as before the setting. Receiving nothing is the
right off, no value of a rule.

An access point's rule may ask for what it has no key for (`ReceiveRule::Keyless`): Data to its own address that says it is
sealed. Of such a frame the port gives the header alone (`RxHead::Keyless`) and no octet, so nobody takes it for a frame; one
of a port that has none offers no such rule in its capabilities.

`InterfaceProtection` is one value for all the interface's associations: open, or CCMP-128 with one
decision of SPP A-MSDUs. Under it the port gives a protected data frame, and a protected
individually addressed management frame, verified or not at all. It changes only while the
interface has no key and no sealed frame laid, since what a change does to a sealed chain nobody
has established; the same value again, as a background scan gives it, is no change. An access point's clients that
cannot share the decision are refused at their association
(`oer_protocols_ieee80211_wire::security::spp`).

**Who holds what.** An engine builds every place of each interface from
its bundle once, where the engine lives, and holds
them for the installation's life. The stop of an interface's data answers at once: what
waits in the port of a link is withdrawn, and a
chain still on the air settles as it ends, or at the radio's stop. At the
radio's stop each place writes its rest in place by the radio's
`Stopped`, lent (`rest(&Stopped)`, which each place has): a key's, a
group's, an agreement's and the rule's places empty, the gate shut. A
place at rest writes only its own state.

## The radio's life

`RadioPort` (module `life`): `start(stopped, channel, now)` and
`poll_start`, `retune(running, channel, now)` and
`poll_retune`, `sleep(running, now)` and `poll_sleep`, `wake(asleep, now)` and `poll_wake`, `stop(&mut StopRight, from)` and `poll_stop`,
`poll_units_home`, `retire(stopped, units)` and
`release(rooms, right)`. The polls but the stop's answer `Result`: a start that
fails is its error, `StartFailed` (the radio stopped and its
`StartFailure`); a retune that fails is its error, `RetuneFailure` (the
radio opened and untuned, `RetuneFailed`, and its `RetuneCause`), which only a stop
leaves. Each cause names the level that failed: of a start the radio, the MAC or the channel; of a
retune the MAC, which did not go quiet, or the channel; of a sleep and a waking RF besides. A stop always ends in `Stopped`, with what the hardware held of
every interface ended: its pairwise and group keys, its receive agreements
and its receive rule cleared, the gate shut and what was on the air ended.
`poll_units_home` answers once every unit the network held is home, and every
transmit buffer that was lent. The engine takes the network's answers in every state of
the data, so whoever polls it lets the engine take them first.
The data's stop writes none of these ends: each place writes its rest by
the radio's `Stopped`.

A run is one value, `Running`, which a confirmed start, retune or waking makes and nothing else does
(`tests/ui/forged_right.rs`, `copied_running.rs`). A stop and a retune take it. Lent, it is the proof
that opens the gate and lets the data flow, so nobody but its one holder, the installation machine, can
say that the radio runs. A retune is asked under the shut gate: it begins with the gate shut, and until
it ends there is no `Running` to open the gate by. There is no restart.

**A radio that sleeps** has RF closed and holds all else: its channel, its keys, its agreements, its rules, its values, and a
TSF of ours. `sleep` is asked under the shut gate like a retune and gives `Asleep`, which is no `Running`: nothing goes and
nothing is heard until it woke, and by the type nobody opens the gate meanwhile. `wake` names no channel, since the port knows
its own. What an operation of the other traits writes while the radio sleeps (a key, an agreement, a receive rule, a value) is
the MAC's and holds behind the waking; none of them needs RF. What the ring holds from before is read as ever.

Between the retirement and the release the engine ends: it gives back every room that crossed to it
with a command (a key's, a link's, a BSS's), and its gate makes `RoomsHome` of `Retired`, which the
release takes. The gate is the installation's one, so an installation that skips its engine's end has no
release (`tests/ui/release_past_the_engine.rs`).

An installation ends by its release and in no other way: its scope returns with `Released`
(`PortPools`' `End`), and one that never returns needs none. What the port was made over beside the
installation's rights stays in its place, the radio at rest, and the next installation's port is
made over it.

## The data path

`GatePort` (module `data`) holds the gate; `PortWake` the facts and
the deadline (`poll_facts`, `deadline`): the instant at which the facts are polled
though nothing asked the task to run, so that what the port waits for by the clock is a fact as any
other. A fact is a level: a poll takes nothing of it, it stands until the call that takes
what it says, and none stands that no call can take. "The port needs a stop" falls as the stop
is asked. 
**A rate is of the channel that it was asked on.** `PortRates::on_channel` lends the channel's mint
(`OnChannel`) to one call, and what it mints is of that call by its type: `rate` checks a rate against
the capabilities and the channel (`PortRate`), `ampdu_rate` whether the port aggregates at it
(`AmpduRate`), and `legacy` takes the legacy rate of a control, a management or a group's frame, which it
does not refuse: that the port tunes to 2.4 GHz alone and sends every legacy rate there is a proof of
the build. The channel does not change inside the call, since what changes it takes a right that the
call is not given. So a rate, a plan and a publication are made anew each time a chain goes, and
nothing that waits keeps one (`tests/ui/rate_past_its_call.rs`, `publication_past_its_call.rs`).

## The transmit side

`TxPort<Q, R, K, BYTES, FRAMES>` (module `transmit`) is the transmit
side as the engine sees it: frames of the engine's logical queues `Q`,
each a list of its own (`TxQueue`, which names by what its chains contend, and
through it the hardware queue), each frame with the engine's record `R`, in the port's `FRAMES` buffers of
`BYTES` octets, sent as the engine's publications at rates of the port's
capabilities `K`. The buffers, their book and the hardware queues are the
port's (`oer-protocols-ieee80211-transmit-book`): the engine sees
no index or view, and of a buffer only that it was lent one. A record is the engine's: the port
carries it, gives it back and never reads it. A publication is the
engine's too, and of its call (`Publish<'c, ..>`): the port gives it to its hardware as the rate and the format
of the PPDU. What went of it, as plain values (`SinglePpdu::went`, `AggregatePpdu::went`), the port
carries with the chain and tells at the chain's end, and nothing makes a publication of them. So the engine keeps nothing of what is on the air. A chain that
starts contends as its publication says, asked once before the start
(`Publish::contention`): a beacon's by its own rule (`Contention::BEACON`), any other's by its category's AIFSN and the backoff drawn in its category's window (`Contention`, module
`contention`). The window is the engine's: it starts at ECWmin, doubles
after a start that delivered nothing and kept a frame, up to ECWmax, and
goes back to ECWmin after a delivery (IEEE Std 802.11-2024, 10.23.2.2);
a draw behind a start that delivered nothing counts from its own start and any other from when the medium fell idle (`CountsFrom`), and a port
whose hardware counts otherwise writes with it what has passed since the medium last fell idle;
the draw is asked at each start of the source the engine's turn lends
(`BackoffSource`). Before it the port asks once what goes ahead of the chain
(`Publish::protection`), when the last frame has joined: every frame to which `Publish::joins`
answered yes is in the chain that starts, so the publication knows how long the chain is. With the
contention the chain's lifetime is asked once
(`Publish::lifetime`, shown the chain's frames): the largest remaining
MSDU lifetime among them, in whole TU, at least one, at most the 500 TU a
`SupportedEdca` admits (`RemainingLifetime`). Where something other than their age ends the chain's wait, a quiet
interval of the network's, the lifetime is no longer than that, rounded down (`RemainingLifetime::within`). A device whose hardware
cuts a chain that waits too long on its queue cuts it at that time; a port
takes back what its hardware does not cut. Either ends as `Withdrawn`:
nothing went, so its frames stay with their numbers, no attempt is spent and
the window stays; the engine drops the expired ones at the settlement. The category's TXOP limit stays in the link's set, the
engine's. The device writes the values and keeps none.

| Call | What it does | Its answer |
| --- | --- | --- |
| `lend(queue, front)` | lends a free buffer for the queue's next frame, whose front is `front` long; it counts for the queue until it comes back | the buffer (`TxTypes::Room`, a `FrameRoom`), or `NoBuffer` |
| `lay::<I>(room, write)` | the buffer came back with its payload written: `write` is given the queue it was lent for and the front's octets, reads what the payload's writer left in them, writes the front over them and answers the frame (`Laying`: its seal, its record, its MPDU's length), which lies at the tail of that queue | `Ok`, or `NotLaid`, the buffer free: `Refused` by `write`, or `Disowned`, `write` not called |
| `unused(room)` | the buffer came back unused: it is free | nothing |
| `disown(queue)` | the buffers lent for the queue are nobody's: each is free as it comes back, and its frame is laid nowhere; the queue has nothing lent | nothing: it waits for nobody |
| `publish(queue, publication)` | of the list's waiting frames, the head's record names the PPDU (`Publish::first`, shown the next record too), an aggregate takes each next frame while it joins (`Publish::joins`); a sealed chain asks its key (`Publish::key`) as it starts | `Published::Sent`, `Nothing` (no frame, or none chosen), `Busy` (the hardware queue of the list's contender has a chain out) or `Lost` (below) |
| `prepare(queue, publication)` | of the frames that wait, as `publish`, but nothing goes: the chain is ready behind the one that the hardware queue has out, whichever queue that is of; neither the contention nor the lifetime is asked | `Prepared::Ready`, `Nothing` (none waits, or none chosen) or `Free` (there is nothing to be ready behind) |
| `ready(contender)` | reads, changing nothing | the queue whose chain is ready there |
| `unprepare(contender)` | the ready chain is none; its frames wait as they did | nothing: it is never refused |
| `settle(next, ended)` | where a chain is ready behind one that was answered, `next` is asked first, of both chains and the end: an answer (`Start`: the contention, the lifetime) says that every frame was acknowledged, and the ready chain goes before the settlement; none, or any other end, and it is none. Then the first chain that ended, of any hardware queue: `ended` makes the settlement from the logical queue and the chain as it went (`Sent`); each frame is asked of it in order (`Settlement::frame`), one that `Leaves` goes with its record and frees its buffer, one `Kept` stays at its queue's front, its record as the settlement wrote it, its MPDU marked by `retry` | the settlement, or `None` while no chain ended |
| `lend_block()` | lends a free buffer for a frame that somebody encodes whole, for no queue: nothing disowns it, it counts for none, and no retirement waits for it | the buffer (`TxTypes::Block`, a `FrameRoom` without a front), or `NoBuffer` |
| `lay_block::<I>(queue, block, length, write)` | the block came back with an MPDU of `length` in it: `write` is given its octets, numbers it and answers what goes with it (`LayingBlock`: its seal, its record), and it lies at the tail of `queue` | `Ok`, or what `write` refused with, the buffer free |
| `block_unused(block)` | the block came back unused: it is free | nothing |
| `rooms_out()` | reads, at once and changing nothing | how many buffers are lent for a queue's frames and not come back, of every queue, the disowned ones among them; a block is none |
| `buffers_free()` | reads, at once and changing nothing | how many buffers are neither lent, for a queue or as a block, nor laid |
| `queue(queue)` | reads, at once and changing nothing | `QueueNow`: the buffers lent for it, the frames laid in its list, and the frames of the chain out of it (zero when the chain out is another queue's); `waiting` is the first less the second |
| `air(contender)` | reads, at once and changing nothing | the air of the contender's hardware queue: `HardwareIs::Free`, or `Out` until the chain is settled |
| `withdraw(queue)` | takes the oldest frame that waits in the list, behind the chain out of it, whatever is on the air; its buffer is free at once | its record, or `None`: no frame waits |
| `rewrite(queue, write)` | lends each frame that waits in the list, behind the chain out of it, oldest first, to `write`: its record, which `write` may change, and its MPDU, of the length laid (`Waiting`); whatever is on the air. For frames that go on under another key | nothing: it is never refused |

A ready chain is no state of its frames: they are counted among those that wait, no record changes, and
nothing of it has left before its start, which is its acceptance point. So taking it back loses nothing.
`withdraw` and `rewrite` of its queue, a key written or removed (`LinkCommands`) and a receive rule set,
changed or ended (`ControlCommands`) take it back by themselves. The frames of the chain ahead of one that
went are taken by `Settlement::left`, which has no answer: a frame that stayed would lie before frames on
the air.

**A contender is an access category or the beacon** (`TxContender`). A beacon alone goes by the
second: it waits a PIFS and draws no backoff (IEEE Std 802.11-2024, 10.3.2.3.4). Which hardware
queue each has is the port's (`ByContender`), and two contenders may have one: then `air` answers
`Out` for both while the chain of either is out. So the caller offers what is due first before
every other chain, and never takes a free answer for one contender as an answer for another.

**A frame says whether it is sealed, and a chain which key seals it.** The hardware seals a
frame by the Protected bit of its header, and its queue always names an entry of the key table;
so what is said at the lay and at the start must agree, or a sealed frame goes under another's
key with a packet number of its own.

- `Laying::seal` (`Seal`) is said of each frame as it is laid, by who writes its header, from the
  one value that the bit is written from.
- A chain is of one seal: a frame of another than the head's ends it, and nobody is asked
  about that frame.
- `Publish::key` is asked once as a sealed chain starts, of its head's record, and answers the place
  of the key (`ChainKey`: a pairwise key's or a group key's of the frame's interface). There is
  always one, since an open chain is started without the question. The record's key is the one
  that the packet number in the frame's header was drawn of, whatever is installed now; a frame
  whose key was replaced is withdrawn by its engine and not published.

**A buffer lent.** Whoever writes the payload holds the buffer, on another task too.
The port knows for which queue each is out, so the engine keeps no list of them. A
link that ends, a key that goes and data that stop disown what is out and wait for
nobody. The front has one length, the lending's: `write` is given that many octets.
A link's front stands for its life, and a link that ended has disowned its buffers. A
buffer that is let go, neither laid nor given back, is out for good, and the
retirement, which waits for each, never ends.

**A laid frame is with its buffer.** What a list of a queue holds is a buffer that holds its frame:
its memory, what the device answered of its lay, its seal and its record are one variant, and no
other state of a buffer has a record. So no call answers that a frame of a queue has no buffer.

An aggregate's outcome carries its BlockAck's report, which names sequence
numbers: the engine marks a frame acknowledged by its record's number, and
the port names no frame. The radio's stop ends each
chain on the air, its outcome `Indeterminate` with `Aborted`, and drops
no frame: the engine settles those chains and withdraws what rests, and so
accounts for every frame it laid. The shared conformance suite
(`oer-protocols-ieee80211-testing-conformance`) runs over the model port
and over the book on a model device.

**A slot's write answers at once.** A slot's right lies in its place
(module `data::slots`) for the place's life: a pairwise key's
(`KeyPlace`), with what its holder keeps of the installed key, or of a key
that waits while the place is empty; a group key's (`GroupPlace`), with what
its holder keeps of the installed key; a receive agreement's
(`AgreementPlace`) and an interface's receive rule (`RulePlace`). A place that
keeps something has one write (`KeyPlace::write`, `GroupPlace::write`,
`AgreementPlace::write`), which its state chooses: the holder says which key is installed or
which agreement added, or that what is there goes. A pairwise key lies in its place while it
waits, and is lent to the write where it lies. The
rule's place keeps nothing, and is read as a proof that borrows it
(`RuleNow::{Off, Set}`), whose methods are the writes. Each write lends the slot's right to the port's sealed write (`LinkCommands::install_pairwise`, `remove_pairwise`,
`install_group`, `remove_group`, `add_agreement`, `end_agreement`;
`ControlCommands::set_receive`, `change_receive`, `end_receive`), which answers at once, and writes the
successor in the place. Nothing of a slot is begun and polled, and no
right leaves its place (`tests/ui/a_key_write_is_the_places.rs`). When a
write runs is its holder's order: the engine writes a link's key only
while nothing written under the installed key is on the air. Values
(the BSS color, HE) are written by `set_values`; a stop leaves them
as they were before the start, as it leaves every key place empty and
every receive rule off: the radio's stop is the end of what a run wrote,
and nothing of it is told or taken down by the run's controller.

**The gate is a place** (`TransmitGate`), one an installation, made by the
mint: shut, open, or closing. What it is lies there alone, and who acts on
it is lent a view (`TransmitGate::now`). `ShutGate::open` is lent the
proof that the radio runs (`tests/ui/open_by_a_foreign_run.rs`); a
publication is lent the `OpenGate`; `OpenGate::begin_close` begins the
closing, which takes back each chain that waits for the air (`Withdrawn`), and
`ClosingGate::poll` shuts the place once what is on the air ended: the data plane's one operation that is begun and polled. A closing
gate is not closed again and an open one not opened
(`tests/ui/close_of_a_closing_gate.rs`, `open_of_a_gate_not_shut.rs`).

## Receive as a round

`ReceivePort` (module `receive`) gives a round's primitives, each sealed
(`Sealed`, which only this crate makes: `tests/ui/sealed_round.rs`), and
`Round` is the contract's: it borrows the port, opens once
(`round_open`), services the ring once at its first `staged`, hands each
staged unit in ring order, taken, as its `UnitHandle` (`Round::unit`,
`Round::lend`, `Round::release`) and returns at its close every unit released
or never asked for (`round_close`), with what comes
next (`Rest`). A unit keeps the port's staging place from the ring's
service to its return and is read where it lies: its `RxHead`, classified once
at its staging, is a data or a management frame's decoded `RxHeader`, or a
control frame's Frame Control (a BlockAckReq), whose reader parses its
bytes; a frame that is neither is counted and goes back to the ring at its
staging, as a frame the air damaged.

**The owner of a taken unit's octets goes with the unit.** The port makes it as the unit is taken
(`ReceivePort::Held`), and from then on its table has of that place the head and the evidence
alone.

**A unit over several buffers is joined in one of the port's few places for it, and the last of
those is not for the network.** The port says of each unit, as it is taken, whom it may be lent to
(`Taken`), and the two are two types: `Lendable`, which `Round::lend` takes for the network, and
`Last`, which it does not. With every such place out the port leaves the next such unit in the ring,
and what is behind it; so one of them stays with the engine, which bounds how long it keeps it. The
controller reads what it is lent at once, so it is lent either (`Round::lend_to_controller`). A unit
of either kind may stay with the engine over many rounds.

**Nothing above the port writes into a received unit.** A round reads it, and a loan is read by
whoever has it, wherever that is (`ReceivePort::Lent`: `AsRef<[u8]>`).

A unit whose owner is dropped brings its buffer home by itself, and the next round's opening
takes it, whether a loan is out or not. Nobody learns whose place that was: it stays taken until
the radio's stop, which frees it (the suite's `a_dropped_unit_keeps_its_place_until_the_stop`).

A place is an `Index<PLACES>` the port
makes of an index of its own places, widened; the contract, the round and an
engine carry it and reduce nothing. The port's table is as long as its places
(`STAGING`, at most `PLACES`, checked when a round over the port is built) and has
an entry for each always, `Staged::vacant` where no unit was staged yet. Its read
of that table is the one site that reduces the index, which changes no value.

**A unit says whether the key it was verified under is still there.** Hardware may
take a key as a frame begins, so a frame that runs as its key is removed or replaced
lands afterwards, verified under the key that is gone. The unit's own bytes do not tell:
two pairwise keys have one Key ID. The port has both halves of the answer, when the frame
began and when the key was written, and says it as it stages the unit
(`RxCryptoStatus::VerifiedUnderAnEarlierKey`). Where it cannot tell, it says the earlier
key: a frame lost at a renewal is one, and one counted under the wrong key bars every
frame of the present one below its number.

## Vocabulary

**An instance's channels are made once**, where it is put together (module `instance`), of the regulatory domain
and the capabilities; for a country that the build names the list is a constant, and a refused channel does not build.
What may be done on a channel is its type: on an `ActiveChannel` the radio may begin to transmit, so a scan asks
there; a `StationChannel`, of a station alone, is that or a passive one, where a scan listens and sends nothing. A
`BssChannel` is an active one of an instance with an access point, made with what the access point advertises
(`ApChannel`), so its start and its switch refuse no channel. An instance with both roles has one list of them for the
two, of one band, which a BSS does not leave. Its price: it sees no network where its access point may not be.

The PHY and channel values come from
[`oer-protocols-ieee80211-wire`](../../wire/src/phy.rs): `Channel` and
`PhyRate`. A port's limits are its capabilities (`LowerMacCapabilities`,
`AmpduCapabilities` with its per-rate `AmpduLengthTable`). An image states its
own, its chip's narrowed, and `LowerMacCapabilities::beyond` names what of them the chip
does not have. A value outside them has no checked type (`SupportedChannel`, `SupportedBlockAck`, `SupportedEdca`). A publication is a `Ppdu`, one
transmission of a single by what answers it (`Single`, whose variant says at which rates it
may go; the retry plan is the engine's) or an aggregate's
(`AggregatePpdu`); outcomes are
`SingleOutcome` and `AggregateOutcome`.
`RxEvidence` and `RxCryptoStatus` describe receive provenance. A monitor's receive metadata are in `contract`
(`MacRxMetadata`), a VIF's EDCA
table is an `EdcaParameterSet`, the monitor boundary (`monitor`) carries
the tap point, the channel context, the observed frame and the injection
request. The access point's receive rules are in `access_point`.

## Implementers

The host model in `oer-protocols-ieee80211-testing-model` implements the
port (`ModelPort`) for the layouts it serves (`Served`: a station alone, an
access point alone, both beside each other) and runs the shared conformance suite
(`oer-protocols-ieee80211-testing-conformance`). No chip implements this
contract yet: the S31 backend has no port.
