# IEEE 802.11 installation machine

`oer-protocols-ieee80211-core-installation`: one sans-IO machine a port,
which decides every transition of the port's installation for every role,
over the radio's life of the [port contract](../../contracts/lower-mac/README.md):
start, retune, the sleep with its waking, halt and release, through the port's start, retune, sleep, wake and stop,
the data plane's stop, the controller's tokens, the network's stop, the
units' return, the retirement and the release. It forbids unsafe code, has
no runtime panic path, and touches no port, no frame and no clock. There is
no restart and no reinstall: a port is installed once.

**A step yields one thing at a time and is resumed with its answer.**
`Machine::step(input, now)` returns a `Step` that borrows the machine. A
step that asks carries the right the call takes and a `Resume`, whose one
method takes the port contract's own answer (the results of the start's, the retune's, the sleep's and the waking's
polls, `StopPoll`, the data's stop, `UnitsHome`, `Retired`) and returns
the next step,
until the step rests (`Step::Rest`: a wake, with the instant of a
deadline, or the next round). A poll's error is an answer too: a start
that failed (`StartFailed`) leaves the radio stopped and ends the request
with its cause, a retune, a sleep or a waking that failed (`RetuneFailure`) leaves the radio
opened and untuned until its stop, and a stop always ends. While a step
is out the machine cannot be stepped (`tests/ui/second_step.rs`, E0499).
`drive` in `oer-protocols-ieee80211-runtime` carries a step out for every
role.

The machine is the one holder of the radio's rights (`Stopped`,
`Starting`, `Running`, `Retuning`, `Closing`, `Asleep`, `Waking`, `RetuneFailed`, `Stopping`, `Retired`)
and of the stop's right, and of the data's rights while the data is
stopped. One event says that the radio runs: the end of the
request that started, moved or woke it, right behind the port's answer. The step that tells it lends the
proof, `Running` (`Resume::live`): whoever receives the end starts the data by it, calls the engine's
`flows` and opens the gate, in that step or later (`Machine::live`). An opened
radio (running, retuning, on its way to sleep, asleep, on its way back, a failed retune) leaves its position only by a
stop: the data is stopped first, at once, and the radio's stop is asked
in the same step. A position holds
exactly the right its name says; a right a step carries out is the step's,
and the machine's position is then out until the answer gives the next one.
A stop lends the stop's right from the step (`Resume::right`); a pump has
no other way to it (`tests/ui/stop_without_step.rs`, E0599). A retirement
takes the network's receive units home (`UnitsHome`, asked by
`Step::MemoryHome`);
the release takes the stop's right with the retirement, of which the engine's end makes the port's
last right (`RoomsHome`) before the port is asked, and after it no
stop can be written. A release's request tells this port's binding to end
(`Tell::EndBinding`), after the network's stop when the release stops it
(`Tell::StopNetwork`): the binding sends nothing down from then on and
gives its receive units back; a
retired installation's binding ended at the release that retired it.

A controller asks from its permit, which it has from the machine, typed by
the radio's position: `LiveStopped` runs the radio, `LiveRuns` retunes it or has RF closed, `LiveAsleep` has it woken. A permit asks and proves
nothing. That the radio runs is `Running`, which never leaves the machine's position and is lent for the
permit: `None` once the run is over, in the step of `Step::Interrupted` already. The proof is a borrow, so
nobody keeps it over a step (`tests/ui/proof_kept_over_a_step.rs`). A retune's request is made under the
installation's shut gate, lent, and takes the permit: from its making until the retune's end gives one
back nobody can ask for the proof, so nothing opens the gate (`tests/ui/open_after_a_retune.rs`,
`retune_under_an_open_gate.rs`). A live permit halts or releases.

A sleep's request is made as a retune's is, and ends `End::Asleep` with a permit of its own type: a radio with RF closed is
no running one, so there is no `Running` to open the gate by until its waking ended `End::Started`. Whoever holds that permit
wakes the radio, halts or releases it, and nothing else. The way back takes no channel: the radio wakes where it fell asleep.

What is asked by the permit of a run that is over comes to an end that says so: a halt ends at once and
returns the permit of the next run; a retune starts nothing and ends `Unreached::Interrupted`, as one that
was interrupted on its way does, with the same permit. A radio is started by a start that somebody asked for
and by nothing else. After a release's request every permit an end returns
is `Spent`, which asks a release alone: the installation's one future is
its release, also when the release's deadline passed. So a run of a
running radio, a retune under an open gate, a second open request, a
run, a retune or a halt after a release's request and a request after a
release cannot be written; the
machine refuses nothing, and each request is closed by exactly one
`Ended`. What is waited for is said (`Step::Held`), never an end; only a
deadline ends a request that waits.

The port's one indication, "the port needs a stop" (`Input::NeedsStop`), is
answered by the stop the machine has: a start, a retune, a sleep or a waking still asked is
given up and its request ends; a running or a sleeping radio's run with no request open
is interrupted, the controller is told, the data stops and then the radio;
elsewhere the stop under way goes on.

The crate's test is the model's search over the real machine
(`src/tests.rs`): the model's environment, bounds and checks, with the
machine built from each state of the model over forged rights
(`life::forge`, the contract's `test-support` feature) and read back into
one. The table it finds equals `tests/model-table.txt`, the output of
`python3 -I design/installation-machine-model-sleep.py --table` of the
notes, line for line, and its states and ways at three wider bounds equal
the model's.

## A move of the radio

`mover::Mover` walks one move: the gate shuts, the radio is retuned, the gate opens there; in a sleep RF is closed
instead and the gate stays shut until it is woken. It touches no
port and no engine; `walk` in `oer-protocols-ieee80211-runtime` carries it over the data engine's gate,
and its retune, its close and its waking are requests of the machine above.

| Ordered | From | To | Begins | Ends |
|---|---|---|---|---|
| `Move::Station` | home | the order's channel, and home again | in its window, before `back` | `Moved`, at home |
| `Move::Home` | home | the order's channel | in its window | `Moved`, there |
| `Move::Widens` | home | the order's channel, of the same primary | in its window | `Moved`, there |
| `Move::Bss` | home | the announced channel | from the announced switch on | `Moved`, there, with the next target time |
| `Move::Sleep` | home | nowhere: RF closed, the gate shut | in its window, before `back` | `Slept`, where it was, with the instant at which its gate was open again |

- **An order brings the permit of the run with the channel it stands on** (`Stands`), and the
  end gives both back. The gate opens by the proof that the machine lends for that permit: where the run
  is over there is none, the gate stays shut and the move ends `GivenUp`. A run has one such permit, so there is one move at a time, and nobody else
  retunes, halts or releases meanwhile.
- **The window is for the beginning.** The gate begins to close at `not_before` at the soonest and not past
  `not_after`. While somebody else has it shut the move waits, and is `Late` behind the window. An
  absence that is over before the gate is shut stays at home, and the gate opens again.
- **An absence ends by its time**, `back`, and is not called home before.
- **A sleep ends by its time, or before it as somebody waits for the air** (`WhoWaits`). The engine is asked at the step that
  finds the gate shut, and then the sleep does not begin (`NotBegun::Wanted`) and RF is not touched; and at every turn of the
  sleep, the first as the radio is asleep, so what came while RF was being closed is not lost. While RF is being closed or
  woken nothing is asked: the end of either is a turn. Nobody else ends a sleep early. What ends it lies with the engine, and
  each raise of a frame, from whichever hart, pends the level, whose pass is a turn.
- **`Input::GiveUp` is for whoever stops the radio.** The permit comes back at once, or with the end of a
  retune that is under way. Before the gate was asked nothing had changed (`NotBegun`); behind that the
  radio serves nobody and its stop is to follow (`GivenUp`).
- **A retune that fails ends the move** (`Failed`), with the permit that the request's end gave: the
  installation machine stops the radio.
- **A turn is owed to a move under way** behind each pass over the data, which is what shuts a closing
  gate, and at the instant of its rest. The runtime makes both in one call (`radio::pass`), and nobody can walk
  the mover otherwise.
- **The [arbiter](../arbiter/README.md) says which move, and when.** No image orders one yet.

Its test (`src/mover/tests.rs`) is a search of every order of time, the air's end, the end of a retune, a close and a waking,
`GiveUp`, somebody else's hand on the gate, somebody who begins to wait for the air in each state, and turns without a
reason. The runtime's tests walk an absence, a sleep and a BSS's move over the engine and the model port.

## The radio's end of the controller's lane

`keeper::Keeper` holds the permit of the run on the data's level, so the controller, on the application's, has none:
it asks, and each thing that it asks ends. The lane has two tickets (`RadioTickets`):

| Ticket | Goes down with | Comes home with |
|---|---|---|
| `asks` | a run, a move, a halt, a release: one at a time | what that came to (`RadioAnswer`) |
| `runs` | a run, beside the first | `RunOver`, once, whoever ended the run |

- **The run's end goes up as the radio is stopped, in front of the end of what ended it**: a halt, a move that
  failed, a start that was refused. A run that the port ended has it alone. The lane is one queue, so no end is of
  a run before.
- **A command is taken while the radio is at rest**, stopped or running. Behind one that is under way the next lies
  in the lane.
- **A command without a run ends**: a move did not begin (`NoRun`), a halt is `Halted`, a release goes.
- **A run brings its ticket in its word**, so one that comes while a run stands is no controller's. It ends both:
  the second ticket comes home by `RunOver`, the run that stands falls as by a halt, and the end is `NotStarted`
  (`Interrupted`). The radio is stopped then, and the next run is a run.
- **A run that ends in the middle of a move** finds the permit in the mover, which is given up
  (`mover::Input::GiveUp`); the halt is asked by the permit of its end.
- **A halt waits for one move at the most**, and so does a release: for the time until the move's window, an absence or a
  sleep, and the retunes, closes and wakings that the port bounds.
- **A release is asked with the controller's tokens of the installation ended**: the keeper answers the machine's
  `EndTokens` for it.

Its test (`src/keeper/tests.rs`) is a search of every order of six commands, of what the two machines answer
and of a run that ends by itself.
