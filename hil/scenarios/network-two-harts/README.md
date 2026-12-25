# HIL network scenario on two harts

The cases of [`network`](../network/README.md), whose library they are, against
[`hil-network-two-harts`](../../images/network-two-harts/README.md): the network runs on
hart 1 and the console that carries its frames on hart 0.

On `s31-c`, 2026-12-25, one run of each scenario:

| | One hart | Two harts |
| --- | --- | --- |
| the lease | 1.009 s | 1.004 s |
| a datagram of 1 octet, there and back, the middle of twenty | 1.44 ms | 1.15 ms |
| a datagram of 1 472 octets | 7.80 ms | 7.78 ms |
| 60 000 octets there and back over TCP | 360 ms | 335 ms |

Most of each time is the wire's, whose frames are questions of the console.

Run it with `cargo hil run network-two-harts --board <board>` under a lease.
