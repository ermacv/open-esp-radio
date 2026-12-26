# The device's half of the host link

`oer-protocols-host-link-device` answers a program's host over [the link](../wire/README.md): one
task holds the stream, hears the requests and writes the answers. It names no chip, no carrier and
no service. HIL's images are its users today ([the chip's agent](../../../hil/agent/README.md)).

The program gives `link::run` its stream (`Transport`), who it is (`Identity`), what hears that it
answers (`Program`), and two values split once at its composition: what observes and what commands.

## A service

`service!` declares what a service answers: a type that has its keys
([`Service`](../wire/README.md#a-message)), and the kind of each endpoint.

- An **observation** (`observe`) is a method of the generated observing trait, called in the step
  that heard the request and answered at once. **It may borrow**: its request from the place where
  the host's frame lies, and its answer from the observing value. So the octets of a request go
  into their place and those of an answer out of it, and nowhere between.
- A **command** (`command`) is a variant of the generated commands enum, run on the commanding
  value: with `commander = …` by an `async` method of the generated trait, without it by the
  program's own `serve::Run`. It owns its request, since another may come where that lay; its
  answer may borrow from the commanding value, and is written from where it lies. It is awaited
  beside the read of the stream; one is in work at a time, and a second is refused busy.

- A **stream** (`stream`) is opened by an observation, whose handler says too whether it is open
  now (`serve::Opened`). Its events go while the host has given credit for them. Two methods more
  are its: whether there is an event, and the event, **lent from where it lies** and written into
  the frame as an answer is. A stream that is opened again begins anew, and the credit of the
  opening before is gone. It has no closing: who gives no more credit gets no more. An event that
  fits no frame closes its stream, and is counted.

A program implements the traits; a missing or extra method does not compile. A handler that cannot
answer still returns its endpoint's response type. Several services are mounted together as
`service::Either`, with a tuple of observing and a tuple of commanding values; nothing is `dyn`.

`image_keys!` declares the program's `ImageKeySet` from what the link serves by itself
(`base::Base`) and the services the program mounts: sorted, deduplicated (a response two endpoints
share counts once) and checked against the wire's bound where it compiles. Two services that serve
one request do not compile.

## The task

Its state is a `Writer` that the program places once and lends: the place of the host's frames, the
place of its own, their number and what the link's health reports. It has one holder, and takes no
lock and no critical section.

It says Hello first. **Unasked it says nothing else but the lines that its lanes let through**, and
of the streams that a host opened what it gave credit for. It
answers by itself who the program is (`GetHello`), its keys, the health of the link, and what a lane
is asked to let through (`SetLevels`). An answer is serialized once, from where it lies,
into its frame (`serve::Frame::write`). A command that gives no answer (`serve::Unanswered`), or an
answer that fits no frame, is refused to the host as internal and counted; a frame that was not made
has used no number, so the host sees no gap.

What follows a command's write (`serve::After`) travels with its answer: a set that declares
`traps = true` may ask for `After::Trap`, and `run` ends with it once the answer is written whole. A
set without it cannot build one. A run ends by a trap or never.

## A log

Each task or level that logs has a **lane** (`lanes::LanePlace`), split once at the composition: the
`Lane` is its writer's, and the link has the ends of all of them (`Lanes`). An interrupt's handler
has none: it counts, and its task speaks. A driver and a protocol's core have none: they answer with
values and errors, and the program decides what is worth a line.

```rust
log!(lane, Info, "ipv4 {}/{}", Ipv4(address), prefix);
```

- **A writer waits for nothing**, host or no host. It asks for room first: a line that finds none is
  not made, but lost and counted, and the host is told how many are missing and where.
- **A line that its lane does not let through is not made**: it costs one read. How a lane begins says
  the program (`Logs::FromTheStart` down to a level, or `Logs::WhenAsked`), and the host changes it
  while the program runs. A program that is measured waits to be asked.
- **What the host asks goes first**, then the lanes, then the streams. Between two of its requests the
  link says one lane's next line or one stream's next event, the lanes in turn and the streams in
  turn, so an answer waits for one event, or for one line and the word of its loss, at the most.
- The line has the time of its writer's clock; the lanes are not sorted among each other.

What a line costs is measured by the case `lines` of the scenario
[`wifi-port`](../../../hil/scenarios/wifi-port/README.md): the radio's task says it under traffic.

The link goes on in the sequence of the frames that the carrier's early writer said before the
stream, and tells once, behind the Hello, how many lines that one lost.

```console
cargo test -p oer-protocols-host-link-device
```
