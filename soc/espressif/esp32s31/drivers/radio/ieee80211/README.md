# oer-soc-espressif-esp32s31-drivers-radio-ieee80211

The ESP32-S31 Wi-Fi driver over the HAL, which fulfils the lower MAC's
contract: its receive side over the receive
ring, its transmit device (`transmit`), the map of the port's keys to the entries of the
MAC's key table (`transmit::entries`) and the MAC's run (`run`).

- **The keeper** (`keep`) is a level task's future: the task of its own
  level, between the MAC handler above it and the port's task below it.
  - Its future lies in the place of its level's task, which awaits it to its end.
  - It is started with the published ring in its place, its walker enabled
    by the port's start.
  - Each entry serves the ring once through `oer-soc-espressif-family-radio-ieee80211-receive-keeper`'s
    queue of the units that go down, its long places, each lent with a joined unit and its ways home,
    and its spares from the set where they rest.
  - It raises the port's task for what went down.
  - An anomaly of the walk raises one indication with no payload and ends
    its service: its end's outcome (`KeeperOutcome`) keeps it. After it the
    keeper serves nothing more and raises nothing more for it; it waits for
    its stop.
  - A stop order makes the walker's edge and ends it. The end gives back
    the ring, the edge, the queues' and latches' ends, its counts and its
    outcome.
- **Who serves the ring** (`server`) is the composition's choice, by a type: the
  keeper on a level of its own (`LevelServer`), or the port's own task as it
  takes units down (`TaskServer`). Both enter one service over the same
  queues, and the port asks both the same: a start, that the MAC received, a look
  before the port asks whether a unit is down, a service before units are
  taken down, what follows when spares or places went up (a pend of the keeper, or
  one more round of the port), whether the walk asks for a stop, and a stop.
  `LevelServer` works over the keeper's line as the platform's contract gives it
  (`LevelTaskLine` of `oer-soc-espressif-family-contracts-platform`), which the
  executor implements for its level task's line; its stop orders the keeper
  (`Order::Stop`), pends its line, awaits its end, retires the line and
  takes the indication its life raised.
  `TaskServer` walks the ring at a look only where there is a reason: a walk is
  owed since the start or since the MAC said that it received, or the last one
  ended before the ring's end. The reason stands until a walk is made. The
  service of a round walks always: the end of a removed key's doubt stands on it.
- **The ring's path runs without the cache**, code and state, so that a walk waits for nothing that
  the engine or the network did to it. Its functions are `#[uncached]`: the link places them and all
  that they reach in SRAM, or is refused with the path. Its state is taken by its type alone
  (`Uncached`): the ring's order (`RingRest::new`), what lies between the server and the port
  (`ReceiveQueues`), the staging places (`RxSide::new`), the port's parts (`PortParts::build`) and the
  set where a loan comes home (`Home::SET`). The long places are ordinary memory: a joined frame is
  copied there. `HalRing::new` takes a ring that somebody else published, and its place is theirs to
  see to.
- **The port's receive side** (`Receive`) starts the ring's server with
  the published ring, the acceptance point; its stop ends the service and brings home what was
  still down, unread. It refuses nothing.
- **The port** (`wifi::Port`) is one type for an installation's life: its rights and its transmit
  side, over the parts below (`wifi::PortParts`), which stay in a place of their own and serve one
  installation behind the other. It is what
  the engine is given: the contract's `DataPlanePort`, `PortRates` and `TxPort`, for both roles, and
  its task's `PortWake`. Its one state lies among the parts and is the radio's
  life, from the ring's parts at rest to the run: the MAC, the line of its handler open, the ring
  served. It starts, moves and stops the radio itself by the contract's `RadioPort` (`wifi::radio`,
  whose table names each position and what it waits for): the session's answers and the end of the
  ring's service pend its task, and its deadline is the next look at a starting MAC's ready edge, or the nearest
  bound of a chain without an end.
  Behind every end it holds what it held before its first start, and the next start writes what
  that one wrote, an installation's release in between or not. A run opens with no receive rule: what an interface receives is its rule's. A stopped radio answers every call: a write
  into its MAC is none.
  A frame that the MAC opened is said to be an earlier key's where its PPDU began before the last removal
  of a key of its kind, by the MAC's own time. An 802.11b frame has no time of its own, so one of the
  present key may be refused too, until a round that began 31 ms behind the removal reads the queue down to
  empty.
- **What the port does at the most** (`capabilities::CAPS`) is stated once. An image makes its own set of it by
  leaving out what it does not want (HE, 40 MHz, a rate) and by its buffers' figures; a port over a set
  that names more does not build, and the error names the first such thing. A form that no run has shown
  over the MAC's queues is not in it. A port with HE does not build either: the causes by which the MAC
  tells of a receive were shown with HT alone.
- **The HE state** (`he`) goes to the MAC in the vendor's order, but for a padding of each constellation's
  own and a leave that writes the start's values (the pairs `he-packet-padding` and `he-leave`). An
  association's color is always its response's; the vendor's own rule is read and was not run.
- **The port's life** (`life`) has two things. `Needs` joins those that ask for a
  stop (the ring's server, the transmit device, the session, the MAC's handler) into the contract's one signal, which stands until its answer.
  `Rights` makes the contract's rights: the radio is said to be stopped for a MAC at
  its reset, which is lent to the call, or for one that never came.
- **The MAC bank's handler** (`wifi_interrupt`) samples STATUS,
  ORs what it holds into its latch (`MacRaise`, `MacSeen`), acknowledges
  the sample and looks again, `LOOKS` times at the most. For a receive (`Received`,
  by two causes that the vendor's clears for nobody) it pends the task that serves the ring, and for a chain's end or for what closes
  its line the port's own, each through its `Pend`, from
  the handler's own witness (`Here`). It reads the bank through
  `MacEvents`, the unit's, which its event registers are wherever they lie, so the
  port's suite enters it over a journal. Where it parts from the vendor's handler: the pair
  `mac-interrupt`.
  It leaves its line closed (`Leaves::Stands`) for a fatal assertion, whose RAW word is kept
  in a queue of depth one (a second while the first lies is latched as
  `FatalWordNotKept`), for a cause that is up behind the last clear, and for an entry that saw
  nothing. The port answers the first two by its stop. Behind the last it opens the line again,
  and the second in a row asks for the stop.
- **The transmit device** (`transmit::TxDevice`) has the MAC's queues while the MAC runs
  (`TxMac::Runs`). Of a stopped radio it has none: it lends and lays buffers and
  settles the chains that the reset ended, and touches no register.
- **A chain has one of three ends of the MAC's**: its completion; its lifetime over in its queue; or the
  slot lost to another queue of ours, of a lower hardware number. The last raises the queue's
  collision bit alone, and while it stands the queue sends nothing and has no timeout. The device
  disables the queue, clears the bit and gives the chain back as `ContentionLimit`, by which
  the engine counts an attempt and widens the window. The bank's cause of it is an event: it goes
  down at the handler's first clear, the queue's bit standing
  (`HW_WIFIMAC_TX_COLLISION_CAUSE_IS_AN_EVENT_20261226`).
- **Every chain is bound by time** (`transmit/bound.rs`). One that waits for the air is taken back at its
  lifetime and a TU, whether its queue's timeout rose or not, and at once as the gate closes; it ends
  as `Withdrawn`, nothing of it sent. One that the MAC has already is on the air, and has its end within
  the longest exchange there is, 25 ms, which the build checks against the image's buffers; without one
  the hardware did what it must not, and the port asks for its stop (`TxAnomaly::NoEnd`).
  `Port::transmit_counts` counts apart what was taken back by an edge, without one and by the gate, and
  the RTS errors without a name, each of which ends its chain as unsent.
- **Who asks the port's task to run**, and what holds each:

  | Source | Held by |
  |---|---|
  | the MAC's handler, for a receive, a chain's end and what closes its line | the suite's `what_rises_asks_whoever_polled_last_to_run` over the port whole, whose stand enters `wifi_interrupt` by an interrupt table; each cause by `mac/tests.rs` |
  | a loan that comes home, where the port wrote its task to the set as it waited for one (`HandleSet::wait`): no staging place was free, or the memory of a stopped radio was asked for | the suite's `a_loan_that_frees_the_only_place_is_told`, `a_ring_that_stands_goes_on_as_a_loan_comes_home`, `a_loan_that_a_stop_waits_for_is_told`; that nobody is asked where nobody waits, `a_loan_that_nobody_waits_for_asks_nobody` |
  | the session, by its answers and its indication | the same case, and `a_start_a_move_and_a_stop_ask_before_they_go_on` |
  | the ring's server where it is a level of its own | `port/tests.rs`: the raises of its fixture; where the port's task serves the ring the MAC's handler asks it |

  The composition says what each of them pends.
- **The line of the MAC's handler** is the port's right (`ClosedLine`, `OpenLine`, which the
  interrupt table's `Closed` and `Open` implement): the last step of a start opens it
  (`MacSeen::listen`), the first of a stop closes it, and a port let go closes it by the guard. A
  port that polls its MAC has none (`NoHandler`).
- **The enables of the MAC's two banks** are the MAC's own: the run's start clears what stands and
  enables the causes that the handler serves, its halt closes both. The power bank is closed as Wi-Fi
  comes up and stays so: its one cause is the station's beat, which nobody starts yet. The open MAC lends it
  (`power_interrupts`), and who opens it holds the enable as a guard of two states, `Masked` and `Unmasked`, whose drop masks every source (`power`).
- **The MAC's run** (`run::MacRun`) is a place that holds the MAC's
  registers. `now` lends the view
  of the state it is in: `Up`, which may `quiet`; `Quiet`, which may `resume` by its channel's powers;
  `Out`, a MAC that did not go idle.
  - `quiet` asks the MAC to stop and waits until it is idle, 45 µs at most, so
    that the PHY may tune. It takes the proof that no chain is out
    (`NothingOut`), which the shut gate's view, the transmit half's answer
    (`TxAir::out`) make; a run whose opening gave its queues up
    (`Silent`) asks for no proof (`quiet_unsent`). The walker, the ring, its keeper and the banks stay as they are.
  - `halt` ends the run from any state: the MAC's timers stopped (the station's
    TBTT and TSF, the access point's TSF), its own banks closed and
    cleared, the MAC asked to stop. It takes the handler's closed line as the proof that nobody
    is entered.
    The MAC goes to the radio's session, whose reset of its block ends every
    stop.
  - The timers lie outside the reset of the MAC's block. So the registers of a MAC whose core is
    open stop them where they are let go without a halt.
  - The module's page lists every word a run switches on with what switches it
    off, and what stays.
- **The powers of its channel** (`powers::ChannelPowers`) are the port's: one table, of the PHY's
  targets (`PowerTargets`) under the least of what the domain permits on the channel, of the board's
  and the owner's limits (`PowerLimits`), and of the cap that the PHY puts there, which the answer to
  a channel brings (`link::Tuned`). It is made anew behind each tuned channel and has two readers: the
  frames' programs, and the MAC's words, which `PreparedMac::open` and `RunQuiet::resume` write
  before the MAC runs there.
- **The radio's life** (`wifi/radio.rs`) is one state, and a right of the contract names where its poll
  drives it: a start to a run, a stop to rest, a move to its channel. A poll goes on from whatever it
  finds, so none waits for nobody. A move leaves the MAC alone until the last chain has its end, by the
  air, by its queue's timeout or at its bound; one that has no end before the MAC's reset fails it.
- **The link** (`link`) is what the port asks of the radio's session, on the
  level below: its MAC, a channel, the halted MAC's reset, and the MAC sent home.
  Each question is an exchange of its own. Where the session's future is let go with one, a start and a
  move end by it (`NoRadio::LetGo`, the channel's failure), and the MAC stays the port's, which asks
  for its reset and for its home again. The session's one indication, that a
  stop is needed, is a latch the port empties when it asks for its MAC.
- **The receive header** (`received`) is the port's to read: how a frame was
  carried in its PPDU, as the port contract's evidence, and none for a format no
  run showed. A joined unit has its header as a rebound one has: a long place
  holds the unit from its first octet, the header's 64, then the frame.
- **The writes of a link and of an interface** (`writes`), for both roles: a key in
  its entry, a receive agreement in its role's bank of eight, a receive rule with
  the interface's address, and the word that says what the MAC does with the
  interface's sealed frames. None can refuse. That word goes back to none with the
  last key of an interface whose rule is off, or with the rule of one without
  a key. The MAC passes more than the rules say, and `LinkWrites::asks` narrows it.
- **The access point's TSF** starts and stops by the port's writes. Its zero is the instant that
  the composition's clock (`PortTypes::Clock`) tells behind the start's last write. It lies in
  `MODEM_PWR`, outside the MAC's reset, so `MacRun::halt` stops it at every stop.
- **The beacon has a hardware queue of its own**, the fifth (`transmit::CONTENDER_QUEUES`), so it
  waits for no other chain of ours. The vendor's goes on voice's.
- **The staging places** (`staged`) are where a unit lies from the queue down to
  its return, over the rounds of the port contract. A unit that the port cannot
  vouch for, or that no interface's rule asks for, goes back at once, counted by
  its reason. As a unit in its buffer is taken, the buffer's owner goes with it
  (the arena's `Held`), and the table keeps what the unit is and the evidence of
  it. The owner is lent on, let go by its reader, or dropped: each brings the
  buffer to one set of handles at rest, from which a round's close takes one for
  each unit released, and a round's opening every one there is, freeing a lent
  place for each that has one. The place of a unit that was dropped is the
  stop's to free (`Staging::stop`).
  That the arena is the ring, a buffer a staging place and a reserve, and that
  the queue down has a cell for all that can be in it, is held at build.
- **A joined unit's owner has its long place** (`HeldUnit::Long`), and so has its loan (`LentUnit::Long`); the
  table keeps how long the frame is. Let go by either, on any hart, the place is handed in to the port's next
  round (`Lent::hand_in`), which frees the staging place and gives the long one back to the ring's server. All
  long places but one may be with the network: the unit that is taken while the others are is told as the
  last (`Taken::Last`), so the network holds up no ring. The controller may be lent any. A ring that
  stands for a long place asks for no round until one is handed in, and a round says so to the engine
  (`RingServer::wants_place`). The keeper of a level of its own says it by its indication at each service
  that ended so. The port forgets it as a place went up, and pends the keeper behind that: one that lacks
  another says it anew.

The crate names no executor and no hart. It is written over the
platform's level-task contract: the keeper raises the port and waits for
its next entry through `LevelRun`, and the port reaches the keeper's line
through `LevelTaskLine`, whose end is all it waits for here, by the proof of its start. A task's own level
is made in its future and never crosses a task: the keeper's start carries the
pend of the port's task, a datum, of which the keeper's future makes its raise
(`keep`'s `raise`) and which its end gives back. The executor implements them, once,
for its `LevelLine`, `OwnLevel` and `LevelRaise`; the composition writes no
adapter. Its code
builds and is tested on the host over a scripted ring (`KeeperRing`). The
HAL's ring implements `KeeperRing` (`HalRing`); a port publishes and releases it itself as
`PublishedRing` (`OwnRing`, at rest `RingRest`).

## Wi-Fi's level

Wi-Fi's level ([`client`](src/client.rs)) is one guard over what lends the
radio's clocks (`LendsRadio`), which the session is over the PHY's guard: `WifiOff::on` powers Wi-Fi up and holds its
modem clocks for the length of a body, and every way out of the body takes them
down. Behind the clocks it closes the WDEVPWR interrupt bank, whose enable lies
outside the reset of the MAC's block. The body is given the MAC's part, whose type says what its block is, and
gives it back off (`MacAtRest`), with no operation: a MAC whose core is open comes back only through its
halt and its block's reset.

The reset of the Wi-Fi MAC's block is that level's to ask (`WifiOn::first_reset`, and
`WifiOn::reset_halted` after every stop): the clocks lend the line `RST_WIFIMAC`, and in the same operation whoever has words inside
the block writes them back (`LendsRadio::write_back`, the PHY's by the HAL's `PhyPartition::write_back_in_the_mac`). The MAC at its reset is the proof: it alone is prepared
(`ResetMac::begin_cold_start`), and the ring's release borrows it.

The root hands out Wi-Fi's registers as the PAC gives them (`WifiPartition`), and `WifiOff::from_partition` puts the
MAC together of them once. It rests so between two installations.

## Protection and what is sent again

Every publication, a frame's alone and an aggregate's, carries its caller's exchange of protection:
none, a CTS-to-self or an RTS with its CTS, with the legacy rate of that control frame. The upper MAC
and the family's policy choose them; the driver gives the calibrated power of the rate. The MAC makes
the RTS or the CTS and its Duration from the queue's request and the programmed PPDU. A management
frame sent by its plan (`ManagementTxPlan`) keeps the plan's rate and has no protection.

A CTS timeout means that the data was not sent. Whether it goes again is the caller's plan, a
management frame's of a fixed rate within the budget it was given. A CTS
timeout and a collision never set the MPDU's Retry bit; an ACK timeout sets it before the next
publication, and later ones keep it. An aggregate that goes again after its protection failed keeps
every MPDU unchanged, the Retry bit among it.
