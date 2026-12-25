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
  program's own `serve::Run`. It owns its request, since another may come where that lay. It is
  awaited beside the read of the stream; one is in work at a time, and a second is refused busy.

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

It says Hello first. **Unasked it says nothing else.** It answers by itself who the program is
(`GetHello`), its keys and the health of the link. An answer is serialized once, from where it lies,
into its frame (`serve::Frame::write`). A command that gives no answer (`serve::Unanswered`), or an
answer that fits no frame, is refused to the host as internal and counted; a frame that was not made
has used no number, so the host sees no gap.

What follows a command's write (`serve::After`) travels with its answer: a set that declares
`traps = true` may ask for `After::Trap`, and `run` ends with it once the answer is written whole. A
set without it cannot build one. A run ends by a trap or never.

What the carrier's early writer lost before the stream is told once behind the Hello, as an
`OER-DIAG` line.

```console
cargo test -p oer-protocols-host-link-device
```
