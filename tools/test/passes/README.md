# What a pass of the engine and a turn of the network cost

`cargo passes` counts the instructions that a pass of the data engine
([datapath](../../../protocols/ieee80211/core/datapath/README.md)) runs on the
chip's processor, and those of the network's service
([runtime](../../../protocols/network/runtime/README.md)), on a computer and without a board. `cargo passes --against
<checkout>` counts another revision beside it. **A report, never a gate**: no
number fails, and nobody has to run it before a review. CI runs it on every
pull request that changes what the program is made of, its base beside its
result, and once a day on `main` beside the images' sizes.

| Package | |
|---|---|
| `program` | The cases: the engine of an access point of fifteen places over the [model of the port](../../../protocols/ieee80211/testing/model/src/lib.rs), and a network that reads, sends or relays |
| `count` | Compiles it as an image is compiled ([the pipeline](../../../build/image/build/README.md)'s profile, flags and extensions), runs each case on [riscv-execute](../../../analysis/riscv-execute/README.md) and prints the report |

## The cases

Each runs eight times unseen and then sixteen times counted, with as few
clients as it can have and with fifteen.

| Case | What one is |
|---|---|
| relayed | A frame of one client's to another, from its landing to its chain's end, with nothing else on the way |
| streamed | The same with two clients that send to each other: the frame before it is on the air when it lands |
| received | A frame for the network |
| sent | A frame of the network's |
| received together, sent together | 32 frames in one aggregate, by the frame |
| nothing | A pass that finds nothing |
| network sends 1, 4, 8, 32 | So many datagrams of 1 472 octets that a program gives at once, until the service waits, by the datagram |
| network sends 60 by 4 a turn | The same where the port has four buffers a turn of the service, so most of them wait in the core meanwhile |

The network is the station image's: a socket of 64 datagrams beside two
connections of TCP and a server's seat that nobody uses. Its port is a wire that
answers as the bridge to the radio does: a buffer is for one priority. But for the last case it
lends as many buffers as it is asked for, so how many go in a turn is the
service's own bound. The executor, the bridge to a radio and DHCP are not in it.

## What is counted

An instruction is the engine's, or in its cases the network's, if the innermost
function around it that is no library's is of it or of what it stands on. The model of the port and
the network of the case are apart: their numbers say nothing of the chip's.

- **Steps**: everything under the function of that name. One step lies in
  another, so they do not add up. A renamed function leaves the list
  (`STEPS` in `count/src/count.rs`).
- **Functions as they were written**: each instruction of the engine's once,
  wherever the compiler inlined it. This list shows what is run needlessly.
- **Functions of the image**: each instruction once too, by the function that
  holds it, with its size. `#[hot]` moves these. The engine's largest ones have
  most of a pass in them, and what lies in them is told by the list above.
- **Lines**: how many lines of 64 octets of the function's code one pass of the
  case runs through. Two functions may share a line.

## Beside the condition

A packet may cost 26 900 cycles received and 24 700 sent, on both harts together
and with everything on them: the port, the network's stack, the application.
That is what 112 Mb/s received asks for. The report puts the engine's part of an
aggregate's packet beside it, at two prices of an instruction: 2.1 cycles, its
code in the cache, and 3.7, as a board ran whole passes of the engine (392 000
cycles for 105 800 instructions a forwarded frame, `relay` behind #2745).

## What it is worth

A number is of the instructions and not of the time: a line of code that is not
in the cache costs what some sixty instructions do. The program is no image, so
its functions lie elsewhere than in one, and a line more or less is chance.

Beside the board (`relay` of the scenario `wifi-port`, an access point with two
clients), with the instructions of the port in both:

| | Board, OFDM 24 Mb/s | Board, HT MCS 7 | `streamed with 2 clients` |
|---|---:|---:|---:|
| Instructions a frame before #2745 | 137 700 | 90 500 | 135 500 |
| behind it | 105 800 | 69 900 | 102 000 |
| the difference | -23 % | -23 % | -25 % |

The board has several passes a frame when frames wait, and fewer when they do
not; the program has always the same.

**On a board a turn of the network may begin with none of its lines in the cache**,
where a radio's level ran before it. The cases of the network have the lines of
one go in their column, which such a turn waits for whatever it brings.
