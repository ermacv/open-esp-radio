# oer-protocols-network-mdns-runtime

The program that has a host found by its name, `lamp.local`, and by its services: the machine of
[`mdns/core`](../core/README.md) over a socket of the [network's service](../../runtime/README.md), and what the application has
of it. `Storage::open` gives both: a `Program`, whose `run` the start gives to the executor, and a `Handle`.

| The application calls | For |
| --- | --- |
| `names` | the names as they are now, whether they are ours, and the address that they are told with |
| `changed` | waiting until one of those is another |
| `end` | the farewell: it comes back as the host has gone, within some seconds |

Who looks for others too has a `Finder` of a `FinderStorage`, whose other half the program takes (`Storage::open_with`). It asks
one question at a time, as the network's `Resolver`, and who drops the wait gives the question up:

| The application calls | For | Ends |
| --- | --- | --- |
| `addresses` | the addresses of `lamp.local`, four at the most | with the first answer, or after four seconds with `Silent` |
| `services` | the names of the services of a kind, as many as the storage has room for, and whether there were more | after four seconds. None is no error |
| `service` | its host, address, port and texts, by the name from the list | as all of it is there, or with `Silent` |

What was found lies in the finder until its next question. **It is a stranger's word.** Whoever is in the network may say that he is
`lamp.local`, and nothing of it is proven. A service's name and its texts are octets with a length, and may hold whatever somebody
wrote: control characters, or what is no UTF-8. Who shows them cleans them, and who must know whom he talks to has TLS.

A service may be on a host that is not of `.local`. Then the answer has the host's name and the port, and no address: the
`Resolver` is asked for that.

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
