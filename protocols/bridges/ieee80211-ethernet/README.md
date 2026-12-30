# oer-protocols-bridges-ieee80211-ethernet

The network's port over the IEEE 802.11 data engine. The network knows a port that lends its
buffers (`oer-protocols-network-contracts-ethernet`), the engine knows a network that answers its
grants (`Sends` and `Receives` of `oer-protocols-ieee80211-core-datapath`), and neither knows the
other: this crate joins the two, and a composition builds it.

| Part | What it is |
| --- | --- |
| `Radio` | the network as the engine sees it, on the radio's level |
| `Both` | two `Radio`s as one network, for an engine that is a station and an access point |
| `Port` | the engine as the network sees it, on the application's level: `FramePort`, `PortWakes`, `FrameSource` |
| `Lanes`, `Marks` | what lies between them, in places that the composition gives, with the wakes that it names: it knows on which harts and levels the two ends lie |
| `qos` | the user priority of a packet |

Each end is made in a place of the composition's and stays there (`Lanes::split`); its task has the
reference, and the network's service takes that for its port.

One pair of ends is one interface, a station's or an access point's.

## Where the network runs

`Lanes` and both ends carry it as their last type, `BelowTheLevel` or `OnItsOwnHart` of the engine, and the composition
names it: the engine holds a chain that is not whole for the first alone (**On one hart a chain waits for its buffers**, in
its page). A `Port` of the first is not `Send`, so a composition that hands it to the other hart does not build.

**A network below the radio's level is told once a pass and not a frame at a time** (`Stands::TOLD`): it cannot run before
the pass is over. It hears of all that the pass put down as the radio's task asks behind it what the network has
(`RadioEnd::poll_sends`); a change of a link is told of at once, with all that lies before it, for no pass may stand behind
the last one. A network on a hart of its own hears of each frame as it is put down: told behind the pass, its answer to a
lone datagram came a tenth of a millisecond later. The radio hears of the places that a turn of the
network's gave as they are given, if it lacked one.

## Two interfaces of one radio

An engine of both roles takes one network. `Both` is that: it has the `Radio` of the station's network and that of the
access point's, and gives each peer's calls to the one whose peer it is, by the engine's own names (`Whose::of`). A
composition keeps no list of peers beside the engine's, and one that says another number of clients does not build.

- Both run on one hart, by their type: one task serves them.
- The buffers that the engine may lend at once are the lesser network's room, for all of them may go to one interface.
- Either network wakes the radio's task (`RadioEnd`), and a received unit asks the room of its own network alone: what one
  does not read holds nothing of the other's.
- Each network is taken down by itself, through `Both::station` and `Both::access_point`.
- **A buffer that one network does not answer holds its access category for the other's peers too**: the air is one,
  and the promise to answer in time is each network's (`network` of the engine).

## Sending

1. The network raises a work: the port finds the link that reaches its station and marks the
   priority there, once until a buffer for it comes.
2. The engine takes the marks at its next intake, chooses who goes, and lends a buffer.
3. The port lends the buffer on, with whom it is for; the network writes the frame where it is sent
   from, and the port answers.

Without a link a station's works wait for its access point, and a group's for the group. A work
for a station that is no client has no way, and ends (`Way::Nowhere`).

How long a client may sleep comes with its link, its Listen Interval, and is what the port answers
`sleeps` with: the network gives up nothing for it sooner.

**What a buffer is for does not change.** One that was lent for a link that ended meanwhile goes back
unused, and what waited is raised for the link that is there.

## Receiving

A unit crosses as it lies. One MSDU by itself is the network's to keep; the MSDUs of an A-MSDU are
shown one after another, each copied by who wants it, and the unit goes home behind the last. The
engine has room for as many units as the lane has free cells, and hears of a freed one only if it
asked in vain.

What the engine does not lend is copied, in the engine's call, into a place of the network's: the
network gives `COPIES` of them, and each comes back written, in its order among the units. A round
takes the places as it begins, so it copies `COPIES` frames at the most, and the MSDUs behind them follow
in the next ones. A frame longer than a place is dropped and counted (`Radio::counted`).

## Order, and what cannot be full

Links, buffers and units go down in one order. So the network has read every unit that came before
a buffer when it answers it, as the engine asks, and knows of a link before it gets a buffer for
it. Each has its cell (`Lanes`). A link that changes faster than the network looks has one change in
the lane, and the newest waits at the radio's end.

`BUFFERS` is the number of buffers that the engine lends at once, its `LENT`, or more: the bridge says
it as `Sends::BUFFERS`, and an engine that lends more does not build with it.

## Two harts

The ends may lie on two harts. The marks are a word of peers for each priority, and one of the peers
whose change of link was read. The network marks what waits behind the change that it read, the
radio takes the marks the other way round, and a mark once taken is never dropped: it is held while
a change of its peer's link is unread. `src/tests.rs` runs this order over the schedules of two
threads:

```console
cargo test --release -p oer-protocols-bridges-ieee80211-ethernet --features loom --lib
```

`tests/both.rs` has the engine of both roles over the model of a port, with a network played by hand behind each interface.

## Two radios

`tests/two_radios.rs` has a station and an access point of ours live over one air, each with a network of ours behind
its engine by this crate ([the radios](../../ieee80211/testing/radios/README.md)): from both starts, over a lease,
datagrams both ways, a search under the link and a link that came back, until the keys are erased and every buffer
and block is home. `tests/end_to_end.rs` has one engine and a peer that is played by hand.

## Ends

- A future of the network's that is dropped holds nothing of the engine's: a buffer that was taken
  out of the lane is answered in that call, and one that lay before a received unit stays in the
  port, for the next turn.
- A network that ends leaves its port as it is, the places to copy into with it, and its next run goes
  on over it. Who takes the port down asks `Port::poll_home` (`Service::recall`): it gives every buffer
  back, and every place to copy into comes home, the empty ones by the radio's next pass. A program
  whose radio runs on goes on asking it, for the radio's retirement waits for its buffers.
- A radio that is taken down for good asks `Radio::poll_end_copies`: the network's next turn says that
  it gives no more, and the places go home. A radio that starts again keeps them.

## Priorities

`qos::station_user_priority` maps an IPv4 DSCP through the station-safe table of RFC 8325: CS6, CS7
and unassigned codepoints fall to UP0. It is a policy, not an authorization: a marking can request
Voice, and the engine decides the final priority from the link's QoS and its admission control.
