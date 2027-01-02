# IEEE 802.11 channel arbiter

`oer-protocols-ieee80211-core-arbiter` arbitrates the channel that a station and an access point of
one radio share. It is sans-IO, forbids unsafe code and neither waits nor performs I/O. Which roles a radio has
is the type of its composition.

Only the arbiter says when the radio changes its channel. It gives one order at a time (`MoveOrder`) and has its end
back: `Arbiter::moved` in a run that goes on, `Arbiter::ends` with the run. How the radio goes, behind which gate and
through which retunes, is the [mover's](../installation/README.md#a-move-of-the-radio) on the data's level.

| The arbiter wants | Orders | Behind its end |
|---|---|---|
| a join or a scan elsewhere, a station alone | `Home`: the port goes and stays | the lease starts, or is cancelled where the move did not begin |
| a stay on another channel beside an access point or a link | `Absence`, with its times: earliest and latest beginning, and the way home | the lease ends: the port is home, or never left |
| to follow the upstream, alone, or our access point's announced switch | `Home`, or `Bss` with the announced target time | home is the new channel, for the lease and each later absence |
| to follow an upstream that runs on more of the band than the port hears (`UpstreamFact::Widened`) | `Widens`, to a channel of the primary where it stands | the same; whatever runs there went on |

- **An order goes when it is due**, `ArbiterPolicy::lead` before it begins, and not when it is known. The run has one
  permit, so while a move waits nothing else is asked of the radio. A halt waits for one move at the most: the lead, the
  longest absence and the retunes that the port bounds.
- **A sleep of the radio is a move** (`Arbiter::sleep`, `MoveOrder::Sleep`): it takes the one place of the station's absence, so a
  visit and a sleep exclude each other, and it goes as it is asked for. It is refused beside an access point of ours or
  one on its way, while the port moves or is to, and where there is no time for its way (`InTheWay`). All but the last is asked
  ahead of the word to the station's access point (`Arbiter::in_the_way`). Nobody
  takes it back: what wants the air is given to the engine, which ends it (`Arbiter::woke`). What else waits for the radio, an
  access point's start among it, goes behind it.
- **An absence ends by its time.** A lease given back in the middle of one ends as the port is home.
- **An absence starts as it is ordered**, for nothing comes back before it is over. What the station gives for its
  channel from then on names that channel and goes there (`FrameGoes::On`).
- **A stay goes only where no BSS of ours is.** With an access point that is asked to stop, or one on its way up, the
  port waits for its word.
- **What did not begin is cancelled as the port moves for the pair**, but for the join that the move is for, and so is an
  absence that would reach into such a move. What was asked while the port was on its way is asked again.
- **A wider channel is gone to behind what was granted.** It has no time of its own, no silence and nobody to tell: an
  absence that is out, or that was granted and waits, comes first and loses nothing, and our access point runs on at its own
  width. A link that is lost, and a move to another primary, take the way there with them: the network's next beacon says
  its width anew.
- **A channel at 20 MHz is on the wider one of the same primary** (`Channel::carries`): a scan or a lease of it there
  needs no move.
- **A pair's move that did not begin** leaves both where nobody is any more: the access point stops and the station
  leaves (`LeaveReason::NotMoved`).
- **A start is told while the port stands**, for the channel where it stands.

The arbiter is built in its place (`Arbiter::place`, which takes the installation's one `ArbiterAuthority`) and stays
there through every end of a move and of a run. `begins` starts a run, `ends` cancels each lease, gives each place back
once, stops an access point that was to run, and has the station told to leave.

The station asks inside its own step and has the answer there: each of its calls takes a place or a lease by value and
gives back what came of it.

| Lease | Asked by | Refused | Given back by |
|---|---|---|---|
| `Visit`, to listen on a channel; it ends by itself | `visit` | `NoRun`: the radio does not run | `visited` |
| `Stay`, a connection's, from its join on; it has no end of its own | `join` | `NoRun`; `TooSoon`, by the policy | `leave` |
| `Absence`, on another channel, away from a stay | `absence`, of a `&Stay` | `NotThere`: the stay does not run now, and its next notice says why | `stays` |

A lease that is given back as its end is owed already changes nothing: the notice follows. The port may go with the pair to
another channel, and back, under a stay: it remains the same lease, and `Moved` names the channel where the port stands.
Sums of times end at the clock's end, 584 000 years ahead, and refuse nothing.

The station's places are its right to one lease and one absence. Places, leases and their names carry the invariant
installation lifetime and the component path, so siblings and other installations cannot exchange them. A place comes
back with the end or the cancellation of its lease, and that is the proof that it ended.
The station keeps its places over its runs (`Station::rested`).

A connected station's absence begins a preparation window behind its request and is ordered only behind
`Arbiter::ready`: its access point heard that it leaves. One that is not ready is cancelled at its beginning.

A link does not outlive its band. When the upstream announces a move to another band, the
station is told to leave (`LeaveReason::AnotherBand`), and neither the port nor an access point
beside it moves: the rates, the slot and the protection of a link were derived of the
band it was made in. So a `Moved` notice stays inside the band.

A join on another channel beside a running access point starts with the
access point's announced move there, by the `ApFollowPolicy`; the move is
never withdrawn, and a second such join within the policy's
`min_follow_interval` is refused with the moment to retry. An access point that does not say in time when it switches
(`AccessPointFact::Switches`) ends the lease (`SwitchTimeout`). One that stops lets the join go alone.

**Its owner wants the access point, and wants it no more** (`want_access_point`, `unwant_access_point`), and no other way
starts or stops it. Beside a connected station it starts on that one's channel. Without a link it has the channel that
the wish names: the port goes there once the station asks for none, and one that gave way goes back to where it ran. One
that stopped though nobody told it to is wanted again by its owner's word alone, so that a restart keeps its delay whoever
connects meanwhile.

**The policy's times fit together** (`ArbiterPolicy::alone`, or `beside` an access point; a constant): an absence has room for both its ways, each of what is
set aside for the air (`quiet`) and a retune, for the shortest listening, and for a lead's worth of delay at its
beginning. Beside an access point it lies between two of its beacons, a guard from each: the interval is checked with
the policy, and the arbiter names it to whoever starts the access point (`Arbiter::beacon_interval`). `quiet` is no
bound of a chain: one that lasts longer takes from the listening.

`coordinator` keeps the access point's follow, search and loss policies
(`ChannelCoordinator`, `ApFollowPolicy`, `ApSearchPolicy`,
`UpstreamLossPolicy`). Coordinator facts, schedules and actions
carry the instance's own channel type (`InstanceChannel`), which the regulatory domain and the
backend's capabilities made. Applying
a start or move therefore needs no second channel conversion that could
discard the command after its state transition. The follow policy's
announcement count is nonzero at construction; it reaches the beacon
announcement without silently increasing a zero count to one.

The station chooses the search channels and requests their leases. The arbiter
places those absences around the access point's beacons and spaces dense
and sparse searches; the coordinator keeps follow and loss state without
an independent poll loop or channel cursor. The station says that it lost the upstream, and the rest follows
from its leases: a visit is one of the search, a stay is a join of what it found, by the rules of any join
(`joins_away` where our access point is on another channel, so its move is announced once), and a stay that
ends without `UpstreamFact::Connected` resumes the search from the original loss instant, including its loss
policy's time.

**Our access point may be wherever the station is.** The arbiter is of an instance's channels
(`Arbiter<C>`). Those of an instance with both roles are `BssChannel`s, where its access point may be, and
only the arbiter of such an instance takes an access point's facts and starts one. So a join beside our access point
has one way, the announced move, and no channel puts the access point out of use. A channel that is none of the
instance's never comes here: the station does not follow its network there.

**Our access point stops for the search as the station asks, and by no clock.** The first visit behind
`UpstreamLossPolicy::after` stops it, and the station has the port alone. A station that asks for no channel
leaves it running.

**An access point that gave way goes back.** Whatever it stopped for (the search, or a move with the
upstream that did not begin) it keeps the channel that it ran on. As the station says that it has
no link and seeks none (`UpstreamFact::NoLink`), the port goes there and the access point starts.

A visit that waits, for that stop or for a start that comes to nothing, keeps all of its listening:
its end is counted from the start of its lease. One that waited while our access point came up is cancelled
(`CancelReason::AccessPointRuns`), and asked for again it is an absence.

An access point that the policies stopped starts again once it said that it stopped, and once the port
is where the upstream is: the way back of a failed scan, or a switch that the port follows, comes first.
The coordinator cannot be copied into another owner.

The access point is told of a switch by its instant (`AccessPointCommand::Switch`, which has what
`AccessPoint::switch` takes): its target times and the count that its beacons say are the engine's, which says
nothing of a switch that is further ahead than one octet counts. A switch before which no beacon goes is put behind one
that says that the clients are to be silent. Where the access point finds that it is too late all the same
(`AccessPointFact::TooLate`), it is told anew. One that starts meanwhile is told once it runs.

**The absences beside an access point step across its interval.** Another network's beacon comes at one phase of our interval
for as long as its interval is ours or a multiple. The place of an absence moves once a round over the channels, by no more than
what one absence listens, so after as many rounds as places each channel was heard at every phase but that of our
own beacon with the guard and one way on either side of it. With the default policy and a dwell of 10 ms that is
nine rounds.

Beacon schedules carry the wire's `tsf::BeaconInterval`, a count of time units
that is never zero.
The arbiter and coordinator use the same TBTT grid: absences start at TBTT
plus the guard, while a switch uses the TBTT itself. What the next slot costs
does not depend on missed beacons.

## Tests

`src/tests.rs` has a case a property. `src/tests/walk.rs` walks 20 000 times through what a station, an access point, a
radio and a clock may do in any order, and holds at each step that one move is out and that the radio can make it, that
each place comes home once, that a stay that started may be left for an absence, also where the port went to another
channel and back, that no deadline is over, and that whatever came the ends bring both places home.
