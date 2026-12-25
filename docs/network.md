# Network and Wi-Fi egress

The boundary between the network and the radio. The radio owns peer and
physical execution state; the network core owns its blocks, sockets and the
choice of work before a frame is built. The application supplies credentials,
an interface's addressing and socket workloads. The network core carries
UDP, ARP, DHCP, ICMP echo and TCP; the runtime gives an application a seat
for each TCP connection.

## The network core

One network implementation: the network core (`oer-protocols-network-core`)
and its runtime (`oer-protocols-network-runtime`), over a role's port. A
network is an instance over one port, which carries one interface: an image
with two interfaces has two instances, each with an address, neighbors,
sockets and blocks of its own.

One image has a network: [`hil-network`](../hil/images/network/README.md), whose
Ethernet frames come from the host over the HIL console, on one hart or with the network on
the second ([`hil-network-two-harts`](../hil/images/network-two-harts/README.md)). `oer`
has no Wi-Fi role in the built tree ([oer](../oer/README.md)), and the radio's
two sides of a port (`NetDevice`, `OwnedTransmit`) are implemented by the host
tests alone. What a composition gives an instance is what its types ask for:

- the blocks (`BlockPlace`) and the right to their brand: a right of the program's own,
  which the network's statics name (`ImageNetwork`) and which the program has once;
- the lanes of each socket (`SocketLanes`, `LendingLanes`) and of each TCP
  seat (`SeatStorage`), the table of connections (`ConnectionStorage`) and
  the numbers of blocks of each (`Plan`), the lane that
  stops the service (`StopLane`) and the watch of its address
  (`ConfigurationWatch`). What has lanes is made where it stays, by its
  `place`: it carries ends of its own, which never leave the executor, so it
  is no value to move into a static. A place in a region the boot zeroes
  (`Place<N, MaybeUninit<_>>`) asks nothing of its type and leaves nothing
  in the flash;
- the interface: its address given (`Interface::new`), given and served with
  DHCP to others from a table the composition lends (`Interface::serving`), or
  leased by the core's DHCP client (`Interface::dhcp`), whose seed the image
  draws;
- the task that polls `Service::run`. An image makes the service in its place
  (`Service::place`) in its start and gives the executor the future that runs it;
  who retires a service (`Service::retire`) makes it by
  value. A socket lives on its network's hart.

Two ends:

- A UDP send completes when the port accepts the datagram
  (`Outcome::Accepted`): API completion is not delivery on air.
- A network's stop hands on what it held: `Service::retire` returns the port,
  the pool and every result, and `DevicePort::give_back` returns the frames the
  port holds and takes back the memory the device returned. A memory given back
  later needs an owner that serves the port's returns
  (`DevicePort::serve_returns`, the runtime's
  [README](../protocols/network/runtime/README.md#the-device-port)).

## Owners

| Crate | Owns | Does not own |
| --- | --- | --- |
| `oer-protocols-network-core` (`protocols/network/core`) | the sans-IO core with one owner: UDP, ARP, DHCP, ICMP echo, blocks, choosing work before a frame is built | tasks, queues, time |
| `oer-protocols-network-runtime` (`protocols/network/runtime`) | the core's task, its sockets, its TCP seats and its local producer, and `DevicePort`, whose frames carry the buffers' tickets and whose notices are the buffers' ends | protocol state, the port's implementation |
| `oer-protocols-network-testing-model` (`protocols/network/testing/model`) | a host model of one shared medium with several peers, and the scenarios over the real stack (its [README](../protocols/network/testing/model/README.md)) | product code; no product package depends on it |
| `oer-protocols-network-contracts-ethernet` (`protocols/network/contracts/ethernet`) | link state, frame and admission errors, the `NetDevice` contract, and `FramePort`, `FrameSource` and `OwnedTransmit`, the core's port | queues, allocator, executor, hardware |
| `oer-protocols-network-wire` (`protocols/network/wire`) | VLAN, IPv4, IPv6 and UDP header fields, TCP headers and options, IPv4 and IPv6 addresses; it depends on `oer-portable-values-wire` and the IEEE 802 wire alone | decisions about a packet, IEEE 802.11 formats |
| `oer-protocols-bridges-ieee80211-ethernet` (`protocols/bridges/ieee80211-ethernet`) | the requested WMM user priority of an outgoing frame from its VLAN PCP or IP DSCP | the final priority, which the station decides from its link |
| the radio's side, which nothing composes today | VIF/peer generations, power-save eligibility, rate and retry state, BA sessions, DMA descriptors, physical credits, terminal TX receipts | sockets |

## Copies of a frame's octets

How often the octets of one frame are copied on its way, and why. A path that copies more is
a fault of its form. A copy leaves its octets behind, so each test takes a frame with octets of
its own down its path and counts the places where they are found: one more than the row says.

| Path | Copies | Why | Test (`protocols/network/runtime/src/tests`) |
| --- | --- | --- | --- |
| Sent, and made as it goes: a producer's datagram, ARP, DHCP, a segment without text | 0 | it is written where the port sends it from | `local.rs`: `a_producer_s_datagram_is_not_copied` |
| Sent by a datagram socket | 1 | it waits for its neighbor and its turn in the network's memory, which a radio's DMA does not reach | `copies.rs`: `a_datagram_that_a_socket_sends_is_copied_once` |
| Sent over TCP | 1 each time it goes | TCP owes the octets until they are acknowledged, and cuts a repeat anew | `copies.rs`: `a_text_that_tcp_sends_is_copied_once_each_time_it_goes` |
| Received by a copying socket | 1 | the application keeps it as long as it likes, and the port's buffer goes home in the same turn | `copies.rs`: `a_datagram_that_a_copying_socket_receives_is_copied_once` |
| Received by a lending socket | 0, and 1 of a frame that the port copied for its form | the application reads it in the port's buffer, within the socket's credit; a frame the port copied is no buffer of its to lend | `lending.rs`: `a_lent_datagram_is_not_copied_and_one_the_port_copied_once_more` |
| Received over TCP | 1, and 2 of a text read before a gap in its cell is filled | no peer chooses how much of the port's memory it holds; the reader gets the window's cell itself, unless the cell still has to take the gap | `copies.rs`: `a_text_that_tcp_receives_is_copied_once`, `a_text_read_before_a_gap_in_its_cell_is_copied_twice` |
| The answer to a ping | 2 | it waits for its neighbor as a datagram does | `copies.rs`: `a_ping_is_copied_twice` |

A copy of a frame's length is written with `oer_portable_values_bounded::copy`, or, where it is
summed on the way, with `Checksum::copied`. A loop over octets takes three to five times as
long. A block's octets begin two off a word, as a datagram's data and a segment's text do in a
frame that begins on one, so the copy that sums goes by words both ways.

The host's frames in [`hil-network`](../hil/images/network/README.md) are written where the
network reads them, and its own where the console does.

## RX and wakes

- A socket's receive mode is explicit at its bind
  (`Service::bind` or `Service::bind_lending::<CREDIT>`). A lending socket
  keeps a datagram in the station's receive buffer under a loan of its
  credit.
- Cross-domain wakes are hints over durable state: consumers check, arm and
  recheck before sleeping. An exhausted work budget self-wakes; real resource
  exhaustion waits for its return edge. RX availability and general
  pool availability (transmit buffers returned) are separate domains.
