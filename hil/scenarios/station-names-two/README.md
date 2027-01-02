# HIL scenario: two boards that want one name

[`hil-station`](../../images/station/README.md) with the feature `names` on two boards, as two devices out of one box: both would be
`oer-echo.local` with a service `An echo`. They are in the network of the laptop's radio, whose access point relays between its
clients; the stand's router keeps its own apart. Its library is that of [`station`](../station/README.md).

Each case begins with both started anew.

| Case | What is checked |
| --- | --- |
| `a-name-that-is-taken` | The first board has the name for some seconds as the second joins. The first keeps it, and the second is `oer-echo-2` and `An echo (2)`. Each finds the other by his host's name, as the one in its list, and by the service's name, with his address, his port and his text; and so does this computer's resolver, Avahi |
| `one-name-at-once` | Both join at one time, so both ask for the name. Each has a name of its own in the end, and they find each other |

```console
cargo hil run station-names-two --board dut=<id> --board other=<id> --features dut=names --features other=names
```
