# oer-protocols-network-mdns-runtime

The program that has a host found by its name, `lamp.local`, and by its services: the machine of
[`mdns/core`](../core/README.md) over a socket of the [network's service](../../runtime/README.md), and what the application has
of it. `Storage::open` gives both: a `Program`, whose `run` the start gives to the executor, and a `Handle`.

| The application calls | For |
| --- | --- |
| `names` | the names as they are now, whether they are ours, and the address that they are told with |
| `changed` | waiting until one of those is another |
| `end` | the farewell: it comes back as the host has gone, within some seconds |

**A name may be another's**, and then the host takes the next one, `lamp-2`. Who keeps the last name over a restart gives it to
`Found` the next time.

The start binds the socket, and says three things of it: that it is in the group, and that what it sends lives for the longest
time, which older hosts ask for (RFC 6762, 11).

```rust,ignore
let socket = service.bind(mdns::PORT, Dscp::default(), Group::shared(), lanes)?;
service.join_group(&socket, mdns::GROUP)?;
service.to_groups_within(&socket, TimeToLive::MOST)?;
service.to_hosts_within(&socket, TimeToLive::MOST)?;
let watch = service.watch(address);
let (program, handle) = storage.open(found, seed);
// One of the executor's futures:
program.run(&mut socket, &mut watch, &timer).await;
```

The right to the network's core has places for the memberships of its sockets (`CoreBrand::with_groups`), and the service one
socket more.

**A run ends** by the application's word, and then the next one ends at once; or with the network or its socket, and the next
run, over the next socket, asks for the names anew. Each time the link or the address is another it does so by itself.

It holds one block of the pool while it waits, for the next message, and needs blocks as long as the longest one
(1 472 octets), which the build checks. What it sends nobody waits for: what the air loses is asked for again.
