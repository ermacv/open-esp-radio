# Network boundaries

This directory owns the network and its contracts with the radio; chip radio
execution belongs to
[`exec`](../../soc/espressif/family/platform/executor/README.md). The network core is
the one network. One image composes it, without a radio ([network](../../docs/network.md)).

| Path | Responsibility |
| --- | --- |
| `port/` | Stack-neutral owned `NetDevice`, Ethernet views, link epochs and typed refusals (`oer-protocols-network-contracts-ethernet`) |
| `wire/` | Ethernet, VLAN, ARP, IP, ICMP echo and transport header fields, DHCP messages, the Internet checksum (`oer-protocols-network-wire`) |
| `core/` | A sans-IO core with one owner: ARP, IPv4, UDP, TCP, a DHCPv4 client or server and ICMP echo over one interface (`oer-protocols-network-core`) |
| `runtime/` | The task that owns the core, its channel sockets, its TCP seats and its local producer (`oer-protocols-network-runtime`) |

A network instance does not create another physical radio owner.
