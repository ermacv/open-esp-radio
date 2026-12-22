# oer-protocols-network-testing-model

One shared medium with several peers, for checking the network's transmit path on
the host. No product package depends on it.

`Medium` is a port and the radio's view of its peers at once: a frame holds the air
for a time set by its peer's rate and retries, one frame at a time, and completes
with what it cost. What the radio estimates is apart from what the air costs. A peer
can sleep or change association, the port can refuse, and a cost can be unknown.
It knows no scheduler, and it answers ARP so the real stack resolves its peers.
As the station's buffers do, a frame's ticket is its buffer's place below the
port's depth, free again only once its notice is taken. `Medium::batch` tells the
ends of that many landed frames at once, or fewer once the air is idle: a Block
Ack's settlements, without modelling the aggregate's air.

The scenarios in `tests/` run the real sockets, service and core, and judge by
what the medium counted, which the service never sees.

It models one radio's air: rates and retries are fixed per peer, and it has no
loss, aggregated air, collisions or other stations' traffic. Its scenarios check
ownership and the service's progress, not claims about real air.

## TCP against another reading

`tests/tcp.rs` runs a connection of the core against smoltcp's, opened by either,
over an air that loses, repeats and reorders, in memory and in the test's time: every octet
arrives once and in its order, both ways, whoever closes first, and every block
comes home. Two ends of our own could agree on a rule both misread. smoltcp is
a dev-dependency of this package alone, which a layer test holds.

## Work per frame

`tests/scenarios/work.rs` composes the transmit path as the load image does:
the real service and core, the image's network geometry and a
local producer of load datagrams, a header and filler, unpaced, to one peer.
The medium's air is so fast that the service bounds the load, as a hart it
saturates does, and it tells a Block Ack's 32 settlements at once. The
service's diagnostics, always on here, and the producer count the work: turns,
places walked, fills and offers.
A case bounds that work per frame.

The counts are the work's shape. Its weight is the case's instruction count on
the host, which a run pinned to one core makes exact to a few hundred
instructions a run:

    cargo test --release -p oer-protocols-network-testing-model --test scenarios --no-run
    taskset -c 0 perf stat -e instructions:u <the scenarios binary> \
        work::an_unpaced_load_takes_each_frame_once_and_walks_one_place_for_it --exact

The medium, the harness and the virtual clock are part of that count and do
not change with the network's code, so the difference between two revisions,
divided by the frames, is the work per frame one removed. `perf record` with
the same event attributes it by function. A host instruction is not a hart's:
the host vectorizes byte loops such as the checksum, which a hart without
vector instructions runs one word at a time, and memory stalls, which a hart
running from PSRAM pays for every copy and miss, are outside the count. The
virtual clock wakes every wait at each advance, and the medium advances at
each frame's landing, so the service waits once a frame here, which a
saturated hart never does.
