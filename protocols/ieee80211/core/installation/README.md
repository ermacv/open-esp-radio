# IEEE 802.11 installation machine

`oer-protocols-ieee80211-core-installation`: one sans-IO machine a port,
which decides every transition of the port's installation for every role,
over the radio's life of the [port contract](../../contracts/lower-mac/README.md):
start, retune, halt and release, through the port's start, retune and stop,
the data plane's stop, the controller's tokens, the network's stop, the
units' return, the retirement and the release. It forbids unsafe code, has
no runtime panic path, and touches no port, no frame and no clock. There is
no restart and no reinstall: a port is installed once.

**A step yields one thing at a time and is resumed with its answer.**
`Machine::step(input, now)` returns a `Step` that borrows the machine. A
step that asks carries the right the call takes and a `Resume`, whose one
method takes the port contract's own answer (the start's and the retune's
poll results, `StopPoll`, the data's stop, `UnitsHome`, `Retired`) and returns
the next step,
until the step rests (`Step::Rest`: a wake, with the instant of a
deadline, or the next round). A poll's error is an answer too: a start
that failed (`StartFailed`) leaves the radio stopped and ends the request
with its cause, a retune that failed (`RetuneFailure`) leaves the radio
opened and untuned until its stop, and a stop always ends. While a step
is out the machine cannot be stepped (`tests/ui/second_step.rs`, E0499).
`drive` in `oer-protocols-ieee80211-runtime` carries a step out for every
role.

The machine is the one holder of the radio's rights (`Stopped`,
`Starting`, `Running`, `Retuning`, `RetuneFailed`, `Stopping`, `Retired`)
and of the stop's right, and of the data's rights while the data is
stopped. A start tells the data it flows (`Tell::DataFlows`); an opened
radio (running, retuning, a failed retune) leaves its position only by a
stop: the data is stopped first, at once, and the radio's stop is asked
in the same step. A position holds
exactly the right its name says; a right a step carries out is the step's,
and the machine's position is then out until the answer gives the next one.
A stop lends the stop's right from the step (`Resume::right`); a pump has
no other way to it (`tests/ui/stop_without_step.rs`, E0599). A retirement
takes the network's receive units home (`UnitsHome`, asked by
`Step::MemoryHome`);
the release takes the stop's right with the retirement, and after it no
stop can be written. A release's request tells this port's binding to end
(`Tell::EndBinding`), after the network's stop when the release stops it
(`Tell::StopNetwork`): the binding sends nothing down from then on and
gives its receive units back; a
retired installation's binding ended at the release that retired it.

A controller asks from its permit, which it has from the machine, typed by
the radio's position: `LiveStopped` runs the radio, `LiveRunning` retunes
it. The second is the contract's, the controller's half of a run: the port's
answer to a start or a retune carries it, and it goes on with the request's
end, kept in no place of the machine. A retune's request takes it under the
installation's shut gate, lent, so nothing opens the gate until the retune's
end gives a new one (`tests/ui/open_after_a_retune.rs`,
`retune_under_an_open_gate.rs`). A live permit halts or releases; the permit
of an interrupted run does nothing else, and the halt, which a stopped radio
ends at once, returns the permit of the next run. After a release's request every permit an end returns
is `Spent`, which asks a release alone: the installation's one future is
its release, also when the release's deadline passed. So a run of a
running radio, a retune under an open gate, a second open request, a
run, a retune or a halt after a release's request and a request after a
release cannot be written; the
machine refuses nothing, and each request is closed by exactly one
`Ended`. What is waited for is said (`Step::Held`), never an end; only a
deadline ends a request that waits.

The port's one indication, "the port needs a stop" (`Input::NeedsStop`), is
answered by the stop the machine has: a start or a retune still asked is
given up and its request ends; a running radio's run with no request open
is interrupted, the controller is told, the data stops and then the radio;
elsewhere the stop under way goes on.

The crate's test is the model's search over the real machine
(`src/tests.rs`): the model's environment, bounds and checks, with the
machine built from each state of the model over forged rights
(`life::forge`, the contract's `test-support` feature) and read back into
one. The table it finds equals `tests/model-table.txt`, the output of
`python3 -I design/installation-machine-model-run-halves.py --table` of the
notes, line for line, and its states and ways at three wider bounds equal
the model's.
