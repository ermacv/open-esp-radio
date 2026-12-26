# IEEE 802.11 topology and channel arbiter

`oer-protocols-ieee80211-core-arbiter` owns one radio's virtual-interface topology and
arbitrates the channel its station and access point share. It is sans-IO,
forbids unsafe code and neither waits nor performs I/O.

`interface` defines `VifId`, `VirtualInterface`, `VifChannelBinding` and
`BoundVirtualInterface`. VIF identity is distinct from `ChannelContextId`:
the station and access point have separate VIFs even when they share one
physical tuning context.

`configuration` validates a requested `WifiConfig` against the backend's
complete `MacServiceCapabilities`. It checks interface addresses, role and
monitor support, assigns deterministic VIF IDs and binds them to the primary
channel context. `WifiPlan` retains the checked station, AP and monitor
configuration; `standalone_monitor` narrows it to an exclusive monitor plan.
Credentials, scan policy, DMA storage and executor resources belong to the
service or composition. Monitor filters remain upper-MAC policy. ESP-NOW's
exclusive station-address plan is at the tag `legacy-unbuilt-2026-12-08`.

Only the arbiter says when the radio changes its channel. It gives one order at a time (`MoveOrder`) and has its end
back: `Arbiter::moved` in a run that goes on, `Arbiter::ends` with the run. How the radio goes, behind which gate and
through which retunes, is the [mover's](../installation/README.md#a-move-of-the-radio) on the radio's level.

| The arbiter wants | Orders | Behind its end |
|---|---|---|
| a join or a scan elsewhere, a station alone | `Home`: the port goes and stays | the lease starts, or is cancelled where the move did not begin |
| a stay on another channel beside an access point or a link | `Absence`, with its times: earliest and latest beginning, and the way home | the lease ends: the port is home, or never left |
| to follow the upstream, alone, or our access point's announced switch | `Home`, or `Bss` with the announced target time | home is the new channel, for the lease and each later absence |

- **An order goes when it is due**, `ArbiterPolicy::lead` before it begins, and not when it is known. The run has one
  permit, so while a move waits nothing else is asked of the radio. A halt waits for one move at the most: the lead, the
  longest absence and the retunes that the port bounds.
- **An absence ends by its time.** A lease given back in the middle of one ends as the port is home.
- **An absence starts as it is ordered**, for nothing comes back before it is over. What the station gives for its
  channel from then on names that channel and goes there (`FrameGoes::On`).
- **A stay goes only where no BSS of ours is.** With an access point that is asked to stop, or one on its way up, the
  port waits for its word.
- **What did not begin is cancelled as the port moves for the pair**, but for the join that the move is for, and so is an
  absence that would reach into such a move. What was asked while the port was on its way is asked again.
- **A channel at 20 MHz is on the wider one of the same primary** (`Channel::carries`): a scan or a lease of it there
  needs no move.
- **A pair's move that did not begin** leaves both where nobody is any more: the access point stops and the station
  leaves (`LeaveReason::NotMoved`).
- **A start is told while the port stands**, for the channel where it stands.

The arbiter is built in its place (`Arbiter::place`, which takes the installation's one `ArbiterAuthority`) and stays
there through every end of a move and of a run. `begins` starts a run, `ends` cancels each lease, gives each place back
once, stops an access point that was to run, and has the station told to leave. Names of leases go on over the runs and
never wrap: `IdentityExhausted` gives the place back. In a radio that does not run a request is refused (`NoRun`).

The station's places are its right to one lease and one absence. Places, leases and their names carry the invariant
installation lifetime and the component path, so siblings and other installations cannot exchange them. A place comes
back with the end or the cancellation of its lease, and that is the proof that it ended.
`StationPlaceReturns::whole` gives both to a station's next run.

A connected station's absence begins a preparation window behind its request and is ordered only behind
`Arbiter::ready`: its access point heard that it leaves. A station whose access point did not hear it gives the lease
back. A lease that ends keeps its absences inside: one is shortened, or refused with the lease's end (`PrimaryEnds`).

A link does not outlive its band. When the upstream announces a move to another band, the
station is told to leave (`LeaveReason::AnotherBand`), and neither the port nor an access point
beside it moves: the rates, the slot and the protection of a link were derived of the
band it was made in. So a `Moved` notice stays inside the band. The station exchanges its lease behind it
(`Arbiter::exchange`).

A join on another channel beside a running access point starts with the
access point's announced move there, by the `ApFollowPolicy`; the move is
never withdrawn, and a second such join within the policy's
`min_follow_interval` is refused with the moment to retry. The switch and one further beacon interval both fit the
clock before anything is announced or counted. An access point that does not say in time when it switches
(`AccessPointFact::Switches`) ends the lease (`SwitchTimeout`). One that stops lets the join go alone.

**The policy's times fit together** (`ArbiterPolicy::checked`): an absence has room for both its ways, each of what is
set aside for the air (`quiet`) and a retune, for the shortest listening, and for a lead's worth of delay at its
beginning. `quiet` is no bound of a chain: one that lasts longer takes from the listening.

`coordinator` keeps the access point's follow, search and loss policies
(`ChannelCoordinator`, `ApFollowPolicy`, `ApSearchPolicy`,
`UpstreamLossPolicy`), and `channel` the channels an access point may not
serve without radar detection: those whose 20 MHz primary channel overlaps a
span `oer-protocols-radio-regulatory` names as shared with radar. Coordinator facts, schedules and actions
carry `SupportedChannel<K>` from the backend's capability check. Applying
a start or move therefore needs no second channel conversion that could
discard the command after its state transition. The follow policy's
announcement count is nonzero at construction; it reaches the beacon
announcement without silently increasing a zero count to one.

The station chooses the search channels and requests their leases. The arbiter
places those absences around the access point's beacons and spaces dense
and sparse searches; the coordinator keeps follow and loss state without
an independent poll loop or channel cursor. `UpstreamFact::JoinFailed`
resumes the search from the original loss instant, including its loss
policy deadline. An access point that the policies stopped starts again once it said that it stopped, and once the port
is where the upstream is: the way back of a failed scan, or a switch that the port follows, comes first.
The coordinator cannot be copied into another owner.

An upstream's switch may lie further ahead than our beacons can count, as its interval may be
longer than ours and a count is one octet. The access point is then told once 255 of its beacons
are left, and until then `poll_deadline` names that instant. A link that is lost before takes it
along; an access point that stops before leaves the port to move with the upstream.

Beacon schedules carry the wire's `tsf::BeaconInterval`, a count of time units
that is never zero.
The arbiter and coordinator use the same TBTT grid: absences start at TBTT
plus the guard, while a switch uses the TBTT itself. The next slot uses a
checked difference, ceiling division, multiplication and addition; its cost
does not depend on missed beacons. If no future slot fits the clock range,
`ScheduleExhausted` returns the admission place without creating a lease.

## Tests

`src/tests.rs` has a case a property. `src/tests/walk.rs` walks 20 000 times through what a station, an access point, a
radio and a clock may do in any order, and holds at each step that one move is out and that the radio can make it, that
each place comes home once, that no deadline is over, and that whatever came the ends bring both places home.

## Known defects

- **No image orders its moves yet.** The controller that carries an order to the radio's lane and its end back is to
  come; the station's tests run over this arbiter and a radio that they play.
- **This README's search description** (the station chooses search
  channels and requests their leases; `JoinFailed` resumes) describes
  behaviour the station does not emit yet (see the station's known defects).
