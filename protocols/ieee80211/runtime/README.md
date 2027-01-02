# Wi-Fi runtime

`oer-protocols-ieee80211-runtime`: the pumps that carry the sans-IO cores'
steps out on the lower-MAC port. A pump decides nothing and holds no
machine: it is a loop over its core's steps.

`installation::drive` carries one step of the [installation
machine](../core/installation/README.md) out, for every role and every
test. It answers each ask on the port, or on the data plane, at once,
passes each message and end on to its party (`Parties`), a start's end with the proof that the radio runs and
the port, lent, and returns the
step's rest. It is a loop of one `match` with no field, and the only caller
of the port's life transitions in the repository, by type: each takes a right
that only the machine holds, and the stop takes the stop's right, which the
step lends.

A begun start, retune, sleep, waking or stop is polled in the same turn: the port's answer to
the poll is the machine's. A release's right (`Released`) goes to the controller with its end, and the
installation's scope returns with it; what the port was made over stays in its place. The data's places stay with the data for the installation's life: at
each stop's end they are lent the radio's `Stopped` and rest (`Parties::rest`). For its stop
and its rest the data plane is lent the port, and what its stop leaves to do comes back with
the deadline of the machine's open request (`Carried`). A round that the machine asks for itself is made
in the step: a retired installation goes on to its release. Between the two `drive` has the data plane
end (`Parties::rooms_home`), whose answer the port's release takes.

`data` is the pump's data half, a pass over the [data engine](../core/datapath/README.md):
`wait` ends when the port or the network has something, when the engine owes a round, or at the
first deadline of the two; `turn` calls each section that has work and no other, in the order
of what the port ended, what it received or the network gave back, the engine's deadline,
and what the network has to send. Every signal is a level, so a wait that is let go loses
none; the installation machine, whose wakes are no signals, has its turn in every pass while it
waits. The installation machine's inputs are not in it:
its caller joins them.

`station` is a station's lane, a `Circulation` of a ticket a kind of command, and its two ends. The
radio's (`RadioEnd`) has the two operations by which a level serves the lanes of whatever roles its engine has
(`level::RolesLanes`): `take_commands` gives the engine what lies in it, and `give_ends`, behind each
section, lets it do what follows a frame that ended and
gives each end up with its ticket. An access point's (`access_point`) has them over four lanes, and who has both roles
is made of the two. The station's (`ControllerEnd`), whose
composition names every ticket of the lane by its kind (`StationTickets`). A command goes through
the lane parted from its ticket, and only here are the two joined
again. What wakes either side is the composition's.

`heard` is the lane by which received frames go up to a controller, a `Circulation` too, whose tickets
rest at the radio's end (`RadioUnits`, with the engine's `UnitDesk`): `take_read` before a pass's turn
takes those that came back, `give` sends a unit up, or the word that a stranger sent data to our access point (`Given`). The controller's end (`ControllerUnits`) takes the next one and says
that it was read, which lets its buffer go home. Both controllers of a radio with two interfaces read
one lane.

Within it `mover::walk` carries one step of the [machine that walks a move of the
radio](../core/installation/README.md#a-move-of-the-radio) over the engine's gate: it closes and opens it at
once, asks the engine who waits for the air of a radio that sleeps or is to, and hands the retune, the close, the waking and
each end to its caller.

`radio` is the lane of the radio as a whole, a `Circulation` of two tickets, and its two ends. `pass` is
a pass of the level that serves it: the port's indication, the sections of the data that have work, and
behind them the installation's machine and a move under way have their turn. Then it takes the commands, as the [keeper](../core/installation/README.md#the-radios-end-of-the-controllers-lane)
decides, and gives the ends up. It is the party of the engine to `installation::drive`: at a start's end it
lets the data flow and opens the gate, and only then the controller is told. The network, the binding and
who takes what the engine gives back at its end are its caller's (`Others`).

`controller::turn` is the turn of the application's level: what lies in the lanes of the [radio's
controller](../core/controller/README.md) goes to it one input at a time, and each of its steps is carried out before the
next. **It is the one place that says in which order the lanes are read**: the radio's lane whole, the other lanes' ends, a run's
end that was read, the received frames (as many as their lane has tickets at the most, each behind what is owed of the one before it), the deadlines, one command of the
application's, and what is owed then. The lanes are a trait (`Lanes`), so that a test may come between two reads, and
`StationLanes`, `AccessPointLanes` and `BothLanes` are those of each set of roles. `Above` is the application with its curve engine
and with whoever takes down what is under the port of a radio that [keeps failing](../core/controller/README.md#a-radio-that-keeps-failing).
A turn gives a lane as many commands at the most as it has tickets, since none comes back but
by the reads that a turn begins with.

`level::serve` is the data's level of a program for one installation, whatever its roles are: a `pass` over their lanes, the
port and the engine, and the wait for the next one, until the installation is released.

`program::serve` is the task that has the controller, whatever the roles are: one installation behind the other, and in each the
one order of a turn (what the application asks, the turn, what it is told, the secret, the wait).
What is a role's is its `Program`: what it keeps over the installations and what it makes of that for each. What the
application asks of the role is the `Application` of that. **The stop of the radio is this task's own question and no role's**
(`RadioStop`): it ends whatever roles run and takes down all under the port, while a Disconnect and a halt end their role alone
and leave the radio to the other. It goes before what is asked with it, and while it is out no role begins anything: that waits
for the next installation.

`handles` is what an application has of it, whatever its roles are: a `Station`, an `AccessPoint` and the `Radio`, each
command a method, and a watch of what stands (`StationWatch`, `NetworkWatch`, `ClientsWatch`), each with one wait, `changed`, whose
first word is how it stands now. A Connect and a Serve are lent their network. **No wait that is let go loses a handle
or a word**, and each method says what goes on then: a Connect does, so another is refused (`GoesOn`) until a Disconnect. Why a
command came to nothing its answer alone says; a watch may have the word of the one before.

`station_alone` is what a program with a station alone has beside it. `application::serve` is the task that has the controller, for good: it answers the
application, whose handle and watch (`Handles`) have an exchange a kind of question, the network lent from its place there to the
controller, and hands the curve's operations to their owner. The controller has the asking end of that owner's exchange, and of
the one's of all under the port: each goes out with a question and back with its answer, so nothing is asked twice. **The lanes outlive an installation**: their places
are split once in the program's life. A stop brings every ticket home, all under the port is taken down, and the next
installation begins with the same ends, all the tickets and the station's block, which is the program's one (`AtRest`). The
controller waits for nothing of the level's: what it commands before the next port is there lies in its lane. `tests/station_alone.rs` runs both tasks, each polled for its own waker alone, over a start,
a stop and a second start.

`access_point_alone` is the same for a program with an access point alone: serve, halt, where the network
stands, and its clients. **The table of the clients is written where its watch has it** (`Clients`): the question lends its place
and the answer gives it back, once somebody came or went since the last answer, with the counts of both, by which a reader sees
that somebody did both in between. How many clients there are places for is the composition's constant. What a role's questions share is in `asks`.

`station_and_access_point` is both on one radio, made of the two and deciding nothing: each role is asked as one that has the
radio alone. A turn takes one command, so of two questions that came together the station's goes first and the access point's lies
in its place for the next turn. `tests/station_and_access_point.rs` has the station's network and a client of ours on one air.

`chains` is what a program hears of the engine's decisions (`Hears`): a type that its composition names. `Chains` counts
how many chains the station sent, how long each was and how it ended, and each frame of the network's that did not go,
once and by its reason (`Lost`), the one that waited until its time was over among them; `()` hears nothing, and has no code and no octet.
Whoever asks the level (`Reads`) is given its word beside the engine's refusals (`Counted`).

`curve::serve` is the task that owns the curve's engine, over the contract's `Engine`: each asker (the station, the access
point's exchanges, a password's token) has an exchange of its own, and the first of the list that asks is served first,
one operation at a time.

`secret` makes the secret of a network of its password, in the task that has the controller: `Making` lies beside the
controller and not in an installation. An application asks by `Asker::secret` (the network's name, the password, its
identifier if it has one, and for which of WPA2 and WPA3) and is answered with the secret as a profile takes it; it
names no hash and no curve. A turn takes as many rounds of a pre-shared key as the composition says (`RoundsATurn`),
and the controller and the others of the level have theirs before the next one. The token's hashes are taken at once,
and its three operations go to the curve's owner over an exchange of their own. **It needs no radio**:
`application::serve` gives it its turns also while it waits for an installation and while a stop is out
(`Making::beside`). **A question whose future is dropped is over**: `Asker` says so by a second exchange, the task
erases the question and what it made of it in its next turn, and a next question waits for that. An operation of the
curve's that is on its way then is ended by its owner, and its answer is dropped. The module knows no role but for the
way of a `Secret` into a station's profile; an access point's program has the same task beside its controller.

`tests/controller` runs it, with the [radios of a test](../testing/radios/README.md), over the real lanes and an access point of the test's own, open or with WPA2, with one of two
levels at their other end (`Plan::by`): the test's (`scripted.rs`), which takes a command or stops by itself between any two
reads of a turn, or the level of an image (`engine.rs`), a pass of the data engine and the installation's machine over the
reference model. A script shows the same over both. A
station and an access point together (`both.rs`) run over the second level alone, whose engine is that of both, and so does an access point alone (`own.rs`); the
level of the two is written once (`passes.rs`), and clients of our own network speak to it.

**Our station meets our access point** over `ether.rs`: two radios, each with its engine, controller and lanes, on one clock and one
air, open, with WPA2 and with WPA3, whose curve runs. Each frame of a meeting is lost behind its acknowledgement, heard
twice or late once.

**What may be asked when is held at the lanes** (`rules.rs`), over every level, script and order of these tests: a run, a halt and a
release only with every command of a role's ended, one move at a time, a linked station's only once its access point heard that
it leaves, and its word that it is back behind every end of that move.

Its other tests run over the reference model. `tests/drive.rs`: a release's memory step waits for the
network's units. `tests/engine.rs`, over the data engine: one source ready calls one section; a
deadline that stands is not lost by a later section; the machine stops the engine's data and lays
its places to rest, twice alike; a buffer that the network holds comes home after the data
stopped; a run that the port ends in the middle of an absence brings both tickets of the radio's lane
home at once, and so does one in the middle of a sleep; a sleep ends at its time or as the network has something.
`tests/station.rs`: a command comes back with its ticket over data that rests, and the lane
ends whole. `tests/heard.rs`: a unit goes up in its order, and its ticket is home again only once the
radio looked.
