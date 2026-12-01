# Network and Wi-Fi egress

The boundary between the network and the radio. The radio owns peer and
physical execution state; the network core owns its blocks, sockets and the
choice of work before a frame is built. The application supplies credentials,
an interface's addressing and socket workloads. TCP has no implementation:
the network core carries UDP, ARP, DHCP and ICMP echo.

## The network core

One network implementation: the network core (`oer-protocols-network-core`)
and its runtime (`oer-protocols-network-runtime`), over a role's port. A
network is an instance over one port: the image lends its storage
(`oer::wifi::NetworkStorage`: the stop's lane, the service's place, the
watch of its address, its channel socket's lanes), its blocks in a zeroed
static of their own (`oer::wifi::NetworkMemory`) and the right to its brand.
A brand lives as long as its scope (`with_local_network`); the build has no
source of one for an image. `oer::wifi::Network::start` takes a role's device and its addressing: leased by the
core's DHCP client (`Addressing::Dhcp`), or given (`Addressing::Given`). The
networks an image starts run in its task group, together in one task: on
hart 1 with the `group` feature, otherwise on the application's
executor. A socket lives on its network's hart.

- A UDP send completes when the port accepts the datagram
  (`Outcome::Accepted`): API completion is not delivery on air.
- A network's stop answers its role's request: the service retires, its
  port gives back every frame it holds and takes back every memory the role
  returned, then it reports; after the report its task keeps the port and
  serves its returns for the rest of the boot, so a memory the role gives
  back late still goes home.

## Owners

| Crate | Owns | Does not own |
| --- | --- | --- |
| `oer-protocols-network-core` (`protocols/network/core`) | the sans-IO core with one owner: UDP, ARP, DHCP, ICMP echo, blocks, choosing work before a frame is built | tasks, queues, time |
| `oer-protocols-network-runtime` (`protocols/network/runtime`) | the core's task, its sockets and its local producer, and `DevicePort`, whose frames carry the buffers' tickets and whose notices are the buffers' ends | protocol state, the port's implementation |
| `oer-protocols-network-testing-model` (`protocols/network/testing/model`) | a host model of one shared medium with several peers, the transmit scenarios over the real stack, and the end-to-end station and network simulation against a simulated access point (its [README](../protocols/network/testing/model/README.md)) | product code; no product package depends on it |
| `oer-protocols-network-port` (`protocols/network/port`) | link state, frame and admission errors, the `NetDevice` contract, and `FramePort`, `FrameSource` and `OwnedTransmit`, the core's port | queues, allocator, executor, hardware |
| `oer-protocols-network-wire` (`protocols/network/wire`) | Ethernet II, VLAN, IPv4, IPv6, TCP and UDP header fields, IPv4 and IPv6 addresses; it depends on `oer-portable-wire` and the IEEE 802 wire alone | decisions about a packet, IEEE 802.11 formats |
| `oer-protocols-bridges-ieee80211-ethernet` (`protocols/bridges/ieee80211-ethernet`) | the requested WMM user priority of an outgoing frame from its VLAN PCP or IP DSCP | the final priority, which the station decides from its link |
| the radio runner (P2) | VIF/peer generations, power-save eligibility, rate and retry state, BA sessions, DMA descriptors, physical credits, terminal TX receipts | sockets |

## TX cost model

The tree has none. The model (`PpduTiming`, `TxCost`, the `MacTxWork`
receipts) lived in the old Wi-Fi backend's `mac::tx_cost` and `mac::tx_work`
(`chips/esp32s31/radio/ieee80211/backend` at the tag
`legacy-wifi-2026-11-20`).

## Transmit memory

The S31 backend's transmit memory (an arena attempt's `TxEstimate`, the
single MPDU's `Completed::cost`, the `TxLease` of a buffer and its home) is
at the tag `legacy-wifi-2026-11-20`, with the backend; the tree's transmit
path is the contract's one chain of frames on a queue.

## RX and wakes

- A socket's receive mode is explicit at its bind
  (`oer::wifi::Copying` or `oer::wifi::Lending<CREDIT>`). A lending socket
  keeps a datagram in the station's receive buffer under a loan of its
  credit.
- Cross-domain wakes are hints over durable state: consumers check, arm and
  recheck before sleeping. An exhausted work budget self-wakes; real resource
  exhaustion waits for its return edge. RX availability and general
  pool availability (transmit buffers returned) are separate domains.
