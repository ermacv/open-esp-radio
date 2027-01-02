# The radio's controller

`oer-protocols-ieee80211-core-controller`: one sans-IO machine a radio, on the application's level. It composes the
[arbiter](../arbiter/README.md), the machines of the radio's roles and the application's policies, and decides what has no
deadline of the air: whether the radio runs and for whom, what is tried again and when, and what the application is
told. It holds no right of the radio. What it wants goes down as a command in a lane, and its end comes back in the same
lane. Its pump is [`runtime::controller`](../../runtime/README.md), which alone says in which order the lanes are read.

## The roles

`Controller<R, T, D>` is over the roles `R`, a closed set (`Roles` is sealed), the tickets `T` of the radio's lane, and the
right `D` to have all under the port taken down. A role that a
radio has not is no field of its controller. `station::StationAlone` and `access_point::AccessPointAlone` have one role each, and
`both::Both` is made of the two, so a role decides alike in either. What their machines say to the diagnostics is the set's own
type (`Roles::Event`).

## The radio

`radio.rs` holds what the controller knows of the radio and where the lane's two tickets are, in one state. A run takes both
tickets, so none is asked before the end of the last one was read.

| | Asked | When |
|---|---|---|
| run | on the channel that the role's machine begins on | somebody is tried now, and no command of a role's is out |
| move | as the arbiter orders | while a run lasts and nothing else is asked of the radio; else the arbiter hears that it did not begin |
| halt | | nobody wants a role, and no command of a role's is out |
| release | with the network's stop | the application shuts down, and the port has the block of every role's frames again |

A run is asked for either role once both ended the last one: a network whose stop is on its way holds the station's
next attempt up, for that stop's end would be the new run's.

**The end of a run is acted on last** (`Controller::ends_read`): what a role's command achieved in a run was given before
that run's end. The arbiter ends the run, each machine is finished, tells what it owes of it and gives its permits, and begins anew
by them.

**A release is asked by the proof that nothing of the roles' is with the engine** (`AllHome`): every ticket, every room and every
block of theirs is here, as each command ended. A role keeps its blocks from run to run and from one installation to the next: they
go back with its tickets (`Retired`), and the port waits for none of them. Of both roles the proof is made of the two.

## A station

The application's Connect is not the machine's: each attempt is a Connect of the machine's, and the application's ends once.

| Connect ends | |
|---|---|
| `Linked` | a link stands |
| `GivenUp` | the policy has no attempt left, with the cause of the last one |
| `Replaced` | a Disconnect or a shutdown took its place |

- A Disconnect and a shutdown are taken in every state, under an attempt and in the pause between two. A Disconnect ends as the
  station has no link, at once where it had none.
- A Connect of a station whose attempts run by the policy begins them anew.
- A link that is over is told as `Interrupted`, with the instant of the next attempt, and one that the policy brought back
  as `Linked`. A station that is given up with no Connect waiting is `Down`.
- The network goes with the Connect, which lends it: the controller has its copy for as long as it wants the link (`Wish::Up`),
  and lends that to the machine at each attempt. So a Connect right behind the end of a Disconnect, or of a station that was given
  up, is taken to another network too: the machine is asked behind its last word of the link before, by which it is idle.
- `Beacons` says how the station reads the beacons of its link where the access point gave a key for them, once a
  change; it is forgotten with the link.
- `TransitionOver` says that the network has WPA3 at each access point: the station takes its pre-shared key no more
  for this network, whoever connects to it again, and who keeps the network keeps it as one of WPA3 alone. It is told behind
  the link by which it came, once. `TransitionUnsaid` says that the station went to another network then.
- The credits of the machine's commands lie in the state in which the machine is asked nothing.

## An access point

The application's Start ends once: `Serves`, with the channel, `GivenUp` or `Replaced`. A Stop is taken in every state.

- **The arbiter alone says when the network starts and stops, and where.** The controller tells it that the network is
  wanted, on its own channel (`AccessPointPolicy::on`) where no station's link names another, or is wanted no more.
- A network that went to another channel with the station is told as `Serves` there, once the radio stands on it.
- A network that is over is told as `Interrupted`, with the instant of the next attempt, and as `Serves` when it runs again; one that is
  given up with no Start waiting is `Down`. One that stops for the station beside it `GivesWay`, which is no failure.
- The network goes with the Start, which lends it: the controller has its copy for as long as it is wanted.
- Who sends it data without a link is told so once a word: a stranger by a Deauthentication, and one that is
  authenticated and not associated by a Disassociation; how many are told in a second the
  [machine](../roles/ap/README.md) bounds. The word comes in the lane of received frames.

**Beside a station that seeks its network** ours comes up between two attempts, for the station has the arbiter's lease
of the channel through each, so behind the end of the first one: joined, on that
network's channel; not joined, on its own, while the station goes on. The first attempt has no absences between our
beacons then, and a network that is gone does not keep ours down. A failure of the radio in that first attempt is
the station's alone.

## What is tried again

`retry::RetryPolicy` is the application's value, one a role, checked in a const item and lent `&'static`: how many attempts
(`Attempts::Endless` or `AtMost`), the first pause, which doubles, and the longest. The library has no value of its own.

- **One failure spends one attempt**: an attempt that failed, a link that is over, a start that was refused and a run that ended by
  itself are one each, and what comes of a failure while its pause runs is counted no more.
- A link makes the attempts whole again. What the application asked for is no failure.
- No pause of a role's is over sooner than the radio's own, so what `Interrupted` says of the next attempt holds.
- Behind a link that stood the pause is the station's own (`StationPolicy::behind_a_link`).

## A radio that keeps failing

`failing::RadioPolicy` is the application's value too, one a radio: how many failures in a row (`most`), the pause behind each,
from which on all that is under the port is taken down, and how long a run lasts that ends the row (`quiet`). An endless policy
of a role's is for a network that is gone; a radio that does not work is not tried for ever by it.

| | The row |
|---|---|
| a start that was refused, a run that ended by itself | one failure more, once for all roles |
| a run that lasted for `quiet` | ended, however the run ends |
| a halt that was asked for | ended: the radio did what it was for |
| the radio is off between two runs | as it was, however long |

- **The taking down** is `Action::TakeDown`, once a failure and with no run there, with the right to ask for it; `Controller::is_down`
  brings that back, which is its end: an owner answers when all is down, and one that is gone took all of it down as it went. The radio
  is not asked to run before nor within the pause. Who does it is the composition: the controller knows no PHY.
- **Behind the last failure the radio is off**: each role that is wanted is given up, by its Connect or Start that waits or as
  `Down`, with `RadioOff` and the failure for its cause, and all under the port is taken down.
- **Off is no state.** The row is over and nobody wants the radio, so the next Connect or Start makes the whole start, without a
  pause and without a reset of the chip.
- A shutdown asks for no taking down any more, and waits for the end of one that is out: the right goes back with what else the
  controller retires with, and so does each role's right to ask the curve's engine.
