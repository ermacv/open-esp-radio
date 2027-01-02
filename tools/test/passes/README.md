# What a pass of the engine and a turn of the network cost

`cargo passes` counts the instructions that a pass of the data engine
([datapath](../../../protocols/ieee80211/core/datapath/README.md)) runs on the
chip's processor, and those of the network's service
([runtime](../../../protocols/network/runtime/README.md)), on a computer and without a board. `cargo passes --against
<checkout>` counts another revision beside it. **A report, never a gate**: no
number fails, and nobody has to run it before a review. The cases run side by side, one on each core, and under `--against`
those of both revisions share the cores; the report does not depend on it. CI runs it on every
pull request that changes what the program is made of, its base beside its
result, and once a day on `main` beside the images' sizes.

It prints what a reader wants first, on one screen: under `--against` what moved by a hundredth and more, then the dearest
frames and prices, what is steep, and where the rest is. `--whole` prints all, as CI does. What it is asked for it prints whole:

| | |
|---|---|
| `--case "station, received"` | The cases with these words in their names, each with its steps, its functions and its calls. Where there is none the command fails and tells the names that are near |
| `--case "station, received" --at 8` | One point of a way that grows, as a case by itself, with the same of it. A number for each axis, as `2,32`; a scenario is played at any number, be it in its list or not, and a way in Rust has the points that it has |

It writes everything as a page, `target/fw/passes.html`. It begins with
the dearest frames, and under `--against` with the cases that grew most; it has a bar of each
case's instructions by whose they are, with each subject's owners, and sixty functions of each list. The page of the images,
`target/fw/index.html`, links it.

| Package | |
|---|---|
| `program` | The cases: the engine of an access point of fifteen places over the [model of the port](../../../protocols/ieee80211/testing/model/src/lib.rs), and a network that reads, sends or relays |
| `chip` | The programs over the ESP32-S31's own port: two whose cases are written in Rust, of the port without a network and with the bridge to one, and three with a whole radio and an application that scenarios tell, a station's, an access point's and a radio's of both: the driver, its ring, the staging, the book, the blocks and the entry of the MAC's interrupt, as the product has them |
| `told` | What the application of a scenario is told, by the numbers that it and the counter agree on |
| `count` | Compiles them as an image is compiled ([the pipeline](../../../build/image/build/README.md)'s profile, flags and extensions), runs each case on [riscv-execute](../../../analysis/riscv-execute/README.md) and prints the report |

**A package declares its programs itself**, in `[[package.metadata.passes]]` of its manifest: the binary, the chip whose
processor runs it, what lies behind its bus, the image whose radio's numbers it is built with, and the file of its words. The
counter names none of them, so a part of another subject is counted by a package with such a table.

**What runs for a frame, for who makes an image.** `cargo passes path` runs the cases that a program's table names as its
`path`, and writes which functions ran in them, in which order and what of each, in the form of the image pipeline
([path](../../../build/image/path/README.md)). Where the image has no room for a case, the next smaller one of its way stands in
its place, and the file says so. `runs-by` in that table names this command's package to the image pipeline. The command is given the program built, and builds and starts nothing: a build of an image that asks for the
path starts it, and it must not come to another build.

```
cargo passes path --elf <FILE> --manifest tools/test/passes/chip/Cargo.toml --program oer-tools-test-passes-station --to <FILE>
```

**The words are the subject's** ([`radio.toml`](radio.toml), by [`words.rs`](count/src/words.rs)): whose its functions are, the
steps that are told apart, what its marks tell of, the entry of its device's interrupt, and what a case may cost. Cases of two
subjects have a table each. A program without words is counted whole, by its functions alone.

**The numbers are the image's.** The build is handed the radio's numbers of the image's manifest, as the image's own build is;
what follows from them comes of the [composition](../../../soc/espressif/esp32s31/ieee80211/src/memory.rs), and what the network
behind it has of the [plan](../../../hil/plan/README.md). No number of theirs stands here. One program is counted with another
image's numbers so:

```
cargo passes --program oer-tools-test-passes-station --image oer-hil-images-station-small
```

An ELF of a program that was built before is counted in the place of a new one, by the words and the bus that the program
declares; so one that a run of CI kept, or that was built with an option of its own, is counted as it is:

```
cargo passes --program oer-tools-test-passes-station --elf <file>
```

A case in Rust whose size follows from the image has its number in its name. **A scenario that asks for more than the image has
room for is left out**, and the command says what of it: clients, datagrams unread, segments under way. A case that does not come to its end is named with what stopped it. The others are in the report, and the command fails.

## Scenarios

**A case of a whole radio is a text**, `scenarios/<name>.pass`, which needs no build of a program. Those of its parts by themselves,
the engine, the port, the bridge and the network over a wire, have no application to tell and are written in Rust.

```
scenario sent-to-a-sleeper
of access point

go
  client 1 sleeps
  program sends 8 datagrams to client 1
  expect the air is empty
  client 1 wakes
  air ends
```

The grammar is common ([`scenario.rs`](count/src/scenario.rs)): `scenario`, whose words it is in (`of`), what is `there`, the steps
`before` the goes, and the steps of one `go`, which is played 24 times unseen and 16 times counted. `#` begins a word to the
reader, and a step goes on in the next line further in. **A list of numbers is a case for each**, and the tool tells what grows
along it: `clients 1 2 4 8`, `1 8 32 datagrams`.

The words are a subject's. The first is a radio with its network ([`radio.rs`](count/src/radio.rs)), `of station`, `of access point`, or `of both`
for the two of them, each in a program of its own. **In a radio of both roles** one plays and the other is linked and silent: `of station
of both` and `of access point of both`; beside the station `clients` are those of the silent access point. Several stand behind commas.

| Word | |
|---|---|
| `clients <n>` (there) | so many are linked; one where nothing is said |
| `each client is watched` (there) | the controller watches the TIDs of each; behind a comma `and its agreement has a time`, for which it may be idle |
| `peer 1 sends`, `client <k> sends` `<n> datagrams`, `<n> echoes`, `of <n> octets` | frames land, as many at an interrupt as the image has told of at once. Behind a comma: `the first last`; `before the network has its turn`; `and <n> as the network takes the first` |
| `each client sends <n> datagrams by turns`, `client <k> sends <n> datagrams for client <k>` | of several; and what is for no socket of ours |
| `program sends <n> datagrams to client <k>`, `to peer 1`, `to each client by turns`, `to the first <n> clients by turns`, `to everyone` | the program gives them at once, and where all its credit is out the air gives it back. Behind a comma `without a stop`: what has not gone at the end of a go goes in the next |
| `program sends on <n> datagrams to client <k>` | what it read, which counts once |
| `peer 1 connects stream 1` | it opens the one connection that the image has a seat for, and the program takes it. Before the goes, or in each one that ends it |
| `peer 1 ends stream 1`, `program ends stream 1` | that side says no more. Once both have, the stream has to be over by the end of the go, and the program lets it go |
| `expect peer 1 has its acknowledgement` | of all that it said to the stream |
| `program sends <n> segments of stream 1`, `peer 1 sends …` | whole segments, of 1460 octets. Behind a comma: `the first lost`, which its sender has to find out; of the program's, `the last lost` and `the last lost twice` too, which a timer alone finds |
| `beacons with DTIM <n>` (there) | an access point has begun its BSS, and a beacon goes each 102400 us, every `n`th a DTIM's. Without it none goes, and nothing can be sent to everyone: the network forgets where a client is after a minute, and then has nobody to ask |
| `expect a beacon`, `… that names client <k>`, `… that names everyone` | one went since the last look, and its TIM has these and nobody else. One that nobody looked for is a failure |
| `address leased for <n> s` (there) | a station has its address of the other side's server, and has it before the first step |
| `client <k> asks for an address`, `each client …`; `renews its address` | of an access point's server: until the client has it |
| `peer 1 takes the address back` | the server refuses what it is asked next |
| `expect the address is leased` | a station was given its address in this go, once |
| `program reads` | all that came, datagrams and the stream; what is there it reads before the network has its turn, as a task does that waits for the next |
| `air ends` | what is published goes and is acknowledged, until nothing more comes of it |
| `expect the air is empty` | and nothing of ours went |
| `client <k> sleeps`, `wakes` | |
| `<n> us pass`, `ms`, `s` | the time of the radio and of the network. Without it a go has a millisecond |
| `nobody has anything` | the level is woken for nothing |

`peer 1` is the other side: a station's access point, an access point's first client. **The hart rests behind every step**, until
nobody is due, unless the step says otherwise. **All that goes in has to come out**: what a go gave and landed is read or on the air at
its end, and of a stream the other side has it in order, or the case fails by the scenario's line. A word that the subject or the role has not is refused by its line before anything
runs, and a test holds that each word has a scenario that uses it.

**The other side of a stream answers by itself** ([`stream.rs`](count/src/stream.rs)), as the air ends: it acknowledges every other
segment, and the last of them as nothing more comes; it keeps what comes past a gap and tells of it at once by selective
acknowledgements; and a segment of its own that they show to be lost it sends once more. Its answers come a millisecond behind
what they answer. It has no timer: what waits for one of its own never comes, and the case fails. So does one where a segment
comes twice that was not lost.

**So do a server of leases and a client of one** ([`lease.rs`](count/src/lease.rs)): an offer, a request, an address given; and a
station's access point says where its address is when it is asked.

Two scenarios whose names differ behind `as`, `sent-as-datagrams` and `sent-as-a-stream`, stand side by side in the report.

**The language stays this small**:

1. It has words and a list of numbers, and no condition, loop, variable or calculation. A new word comes with the case that needs it.
2. What that is not enough for is a scenario written in Rust of the same steps (`radio::Step`), and no new construct of the language.
3. It is the passes' alone: the scenarios of a stand are their host programs, and do not use it. It says what the application of
   the passes' own programs is told, and where an image itself is run there is nothing for it to say.

The frames are made on the computer, and the application in the interpreter does one thing after the other as it is told
([`told`](told/src/lib.rs)). So what is counted is the product's.

## What grows

Beside its cases a program has ways that it runs at every point of two axes (`grows!`): how many there are of something, as
clients, and how many frames go together, each up to what the image has places for. An axis has the name that the program gives
it. Of each way the report tells

- **its base, and the price of one more along each axis**, those that lie the nearest to all its points (the least squares);
- **whether they say what was counted**: the point that they miss by the most, where that is more than 5 % of it. A cost of each
  frame for each client is no sum of a price a client and a price a frame;
- its curve, by the frame;
- the steepest: how much more a frame costs as there are the most along an axis in place of the least. They stand among what
  calls for attention, one that doubles as a warning.

## The code that no case runs

The functions that the words give an owner and that no case entered, not in the count, nor before it, nor as the program is set
up. Those whose author marked them to run without the cache (`#[uncached]`) come first, then the largest. The ELFs of the programs
name them, and nobody keeps a list: it is the code of the image's radio and network as far as a program holds it, so what the
application's level alone has, the controllers, is not in it. It is told where every case of every program was counted.

## The history

`cargo passes history` tells what the cases cost by the merges of `main`, and which merge moved them. It is a page,
`target/fw/passes-history.html`, made of a file with a line a revision: the instructions a frame by their owners, and the lines.

| Command | |
|---|---|
| `history night` | Counts the newest merge, and where a case moved by a hundredth or more since the point before, halves the merges between until the one is found: each half that moved, the widest move first, twelve counts at the most (`--most`) |
| `history add <revision>...` | Counts these, as a day that is missing |
| `history take` | Takes the file that the last run of CI on `main` keeps, by `gh`, beside what is there |
| `history page` | Writes the page alone |

**A case that gets another name keeps its line**: [`renamed.toml`](renamed.toml) has the names that were, each with the one that is, and the
history and a revision beside this one are read by it.

**The sources are the truth, and the file is a store of what was counted.** What it has lost is counted again. A revision is
counted in a worktree by the tool of today, with its own programs and words; one that cannot be built or read has no number, and
the page says why. The first that can be read is that of #3245.

What is not seen: two merges that undo each other between two points, and one that moves a case by less than a hundredth. A case
that is dearer by three hundredths than thirty days before, without a merge to its name, is told as one that creeps.

**Two numbers that do not compare stand on no one line.** Who changes a case, or how it is counted, so that its number is another
one raises `counting` in the words; the lines begin anew there. `--against` says so where the cases or their count changed, nothing of
what is counted did, and a number moved.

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
| network hears 1, 8, 32 | So many datagrams of 1 472 octets that lie at the port at once, each copied into a block, read by a program and let go, by the datagram |
| network streams 1, 8 | So many whole segments of a program's over TCP, until the service waits, by the segment. What acknowledges them comes behind the go |
| network is acknowledged 2 | The one acknowledgement of two segments |
| network hears a stream's 2, 8 | So many whole segments that lie at the port at once, read by a program and let go, by the segment. The network acknowledges every other one |

The network is the station image's: a socket of 64 datagrams beside two
connections of TCP and a server's seat, which the cases of a stream use. Its port is a wire that
answers as the bridge to the radio does: a buffer is for one priority. But for the last case it
lends as many buffers as it is asked for, so how many go in a turn is the
service's own bound. The executor, the bridge to a radio and DHCP are not in it.

### Over the chip's own port

The names of these begin with `port`. The program is entered as the runtime enters an image. It takes the chip, sets the
MAC up and starts the port, all by the product's own code, and nothing of that code is made for it.

| Case | What one is |
|---|---|
| nothing | A pass that finds nothing |
| received 1, 4, 8, 12, 16 at once | So many frames of an agreement that one interrupt tells of, by the frame. Two of them give what a pass costs and what a frame does |
| received and home late | A frame whose unit the network lets go behind the next one's landing |
| received by a network behind | A frame that finds the network without room, which it has behind that |
| relayed, sent 1 | As above |
| sent 4, 8, 32 at once | So many frames in one aggregate, by the frame: an image may have chains as short as the first |

The devices are the models of the driver's tests
([the MAC's](../../../ip/espressif/wifi-mac/model/src/lib.rs)). They stay on the computer: the evaluator gives them each
access of a register, and what they do is no instruction of the count. The memory that the MAC reaches lies with them.
A case says what the air does by a call of an empty function: a frame lands, the air ends what is published and says
whether that was anything, the MAC interrupts. The evaluator then enters the program's own handler.

Its network answers a buffer in the call that grants it and says how many frames wait, as the product's does. The
radio's session is not in it, which answers at the start alone.

### Over the bridge

The names of these begin with `bridge`. Between the engine and the network lie both ends of the
[bridge](../../../protocols/bridges/ieee80211-ethernet/README.md), with the lanes of the access point's image, and the
network's end is read and filled by hand.

| Case | What one is |
|---|---|
| received 1, 4, 8 at once | So many frames that one interrupt tells of. All of them find a cell of the network's |
| sent 1, 4, 32 at once | So many frames that wait for one client, which the network writes into the buffers as they come |

The radio goes until it has nothing left, and then the network has a turn, and so on. **On two harts they go beside
each other**, so more frames find a cell there than here, and a pass may find fewer buffers answered. What the ends
wake is counted and wakes nobody: a wake's own price is the executor's.

It is a program of its own beside the one above. Two networks in one program are two engines, which the compiler
makes otherwise than the one that an image has: the cases above cost 1 to 4 % more so.

### A station whole, on one hart

The names of these begin with `station`: a program with a socket, the network's service, both ends of the bridge, the
engine of a station and the chip's port, with the numbers of the station's image. `station, received` is some of what
`port`, `bridge` and `network` count apart, and the wakes and turns between them, which those cases choose and this one
does not. **The data's level is the product's own**, [`level::serve`](../../../protocols/ieee80211/runtime/src/level.rs):
beside the data's turn a pass has the wait, the look at what came, the commands and their ends, and the installation's
machine. The machine starts the port. One rate stands for the family's rate control, and the timer's registers are not in it.

| Case | What one is |
|---|---|
| nothing | A wake of the level for which nobody has anything: one pass, and the wait behind it |
| received 1, 4, 8 at once | So many datagrams that one interrupt tells of, from their landing until a program read them |
| received 8 and 8 meanwhile | Eight, and eight more that land as the network takes the first |
| received 48 behind | Three more than the staging has places for, eight an interrupt, that land before the network has its turn: they take every place of the staging, the ring is left with the last of them, and most wait for the network until it reads. So does a hart that is short of time find them |
| received 24 behind, 24 behind a hole | A chain, no longer than an agreement's window, as an access point makes them, eight an interrupt, before the network has its turn: in its order, and with its first frame lost, which comes as the last. The reorder keeps all the others until then |
| sent 1, 4, 32 at once | So many datagrams that a program gives at once, until the air has ended each |
| sent 32 more | So many of a program that gives all that it can: the air ends a chain only as no more can be given, so the network waits for room all the while, as beside a stream |

**The order is one hart's.** The data's level lies above the network. Whatever makes it due, the MAC's interrupt or the
network's end of the bridge, has it run behind that very call of the network's port, in the middle of the network's turn.
A chain goes as the bridge of a network below the level lets it
([`BelowTheLevel`](../../../protocols/ieee80211/core/datapath/src/network.rs)). What the hart's entries and the executor
cost is not in it.

### An access point whole, on one hart

The names of these begin with `access point`: the same with the engine of an access point, places for fifteen clients, a
DHCP server in the network, and the numbers of the access point's image. The clients' links are open, no beacon is begun, and the controller is not in it.

| Case | What one is |
|---|---|
| nothing, nothing with 15 clients | As a station's |
| received 1, 4, 8 at once | As a station's, of one client |
| received 8 with 15 clients | The same with fourteen that say nothing |
| received 8 of two, of 15 | Of so many clients by turns, one interrupt for all |
| sent 1, 4, 32 at once; 32 with 15 clients | To one client, and with fourteen that nothing goes to |
| sent 32 to two, to 15 by turns | So many that a program gives at once, each to the next client |
| sent 32 to 15 watched | The same to fifteen, whose TIDs the controller watches, as it does for their agreements |
| sent 32 to 15 of a time | As those that are watched, and each named a time for which its agreement may be idle |
| sent 32 to 8 beside 7 asleep | To eight by turns, with seven that sleep and that nothing waits for |
| sent 32 more | As a station's |
| sent 8 to a sleeper | So many for a client that sleeps, which says then that it is awake, until it has them |
| relayed by a program | A client's datagram that a program reads, and one of the program's to another client |
| received for another client | A client's frame for another, which the network drops: the product passes nothing on |

### A radio of both roles whole, on one hart

The names of these begin with `both`: one engine of a station and of an access point, with a bridge to a network of each. One role
works, which the name says, and the other is linked and silent. So each stands beside the same case of a radio with that role alone, and what
differs is the cost of the other. The numbers are those of the image of both.

What the whole radios have in common lies in `chip/src/whole.rs`, the link of a station in `chip/src/station/link.rs` and the clients of an
access point in `chip/src/served/clients.rs`.

## What is counted

An instruction is counted if the innermost function around it that is no library's is of this repository. What stands around
it in a case, the case's own code and the packages that the words name `around` (the model of the port, an allocator), is
apart: its numbers say nothing of the chip's.

Over a chip's devices a second table parts the instructions by their owners, as the words have them. Of a radio these are the
engine, the driver, the bridge, whose network's end stands apart, for it runs on the network's hart where there are two, and the
network. What several use, a queue or a number's type, is of whoever called it. Beside them stand what the program told of by
its marks, and the loads and stores of registers: **they are a number and no time**, for each waits for a bus.

- **Steps**: everything under the function of that name. One step lies in
  another, so they do not add up. The words name each by its whole path, so a
  namesake in another package is none. **A step that is no function of the
  program refuses the run**: renamed, it would be read as one that costs
  nothing. A step that no case runs has no row.
- **Who called whom**, a tree for each case on the page, and in the text where cases are asked for by `--case`: a function under
  each that called it, its instructions with those of all under it, those of its own, and how often it was called, by the
  frame. What is inlined stands where it was written, and no calls of it are told. What has less than a hundredth of the case
  is one branch with its neighbors. Under `--against` a branch has its difference to the same calls of the other revision. A
  way that grows has no tree.
- **Functions as they were written**: each instruction once,
  wherever the compiler inlined it. This list shows what is run needlessly.
- **Functions of the image**: each instruction once too, by the function that
  holds it, with its size. The largest ones have
  most of a pass in them, and what lies in them is told by the list above.
- **Copies**: what a frame moves by calls of `memcpy` and `memmove`, who asked
  for each, how many octets and how often, the largest first. The program's
  state stands apart from the frames' octets: a copy is of a frame where a slice
  of octets was asked for, and of state where a value moves. What the compiler
  copies in place by loads and stores is no call and is not seen; the image's
  own reports have the largest of those
  ([image checks](../../../build/image/checks/README.md)).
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
where a data level ran before it. The cases of the network have the lines of
one go in their column, which such a turn waits for whatever it brings.
