# oer-protocols-network-wire

Allocation-free VLAN tag, ARP, IPv4, IPv6, ICMPv4 echo and UDP
header fields, TCP headers and options, DHCP messages, DNS questions and answers, and the Internet checksum. It depends on `oer-portable-values-wire` and the IEEE 802 wire alone.

| Module | Fields |
| --- | --- |
| `address` | `Ipv4Address`, `Ipv6Address` |
| `arp` | ARP for IPv4 over Ethernet |
| `checksum` | The Internet checksum and the IPv4 pseudo header |
| `vlan` | VLAN Tag Control Information and the enclosed EtherType |
| `ip` | IPv4 and IPv6 fixed headers, Differentiated Services field and DSCP |
| `transport` | The ports TCP and UDP share, and the UDP header |
| `tcp` | A segment: its header, its options (maximum segment size, window scale, SACK) and its text, read and written; sequence numbers and windows as types |
| `icmp` | ICMPv4 Echo and Echo Reply |
| `dhcp` | DHCP's fixed fields, magic cookie and options, read and written |
| `dns` | A question for the IPv4 addresses of a name, written, and the answer to it, read; names as they are typed and as they lie in a message |
| `dns::multicast` | The messages of multicast DNS (RFC 6762), read and written: what a host has for its name and its services (RFC 6763), what it asks and what it is asked, and which of two hosts keeps a name |

A parse returns a checked value over the caller's bytes or a typed refusal;
a valid header of another kind (another EtherType, another IP protocol) is
not an error. IP options and extension headers are not interpreted; a parse does
not check a checksum.
The EtherType values are the IEEE 802 wire's, which the LLC/SNAP header of the
IEEE 802.11 wire carries too.
