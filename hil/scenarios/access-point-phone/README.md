# HIL scenario: an access point of ours and a phone on it

The stand's [phone](../../../lab/phone/README.md) on the network of
[`hil-access-point`](../../images/access-point/README.md). Its library is that of [`access-point`](../access-point/README.md).
It is run by hand, and only where the phone is there. The phone does what its operations do and nothing
else: it joins a network that it is offered, pings and forgets it. So what came to it is told by the router, which listens, and by
what the phone acknowledged.

| Case | What is checked |
| --- | --- |
| `joins` | By WPA2, WPA3, both in one RSN element, and both with SAE in the elements that override it, the phone joins and is answered. Of the two ways in one RSN element it takes SAE, and the pre-shared key where SAE stands in the other elements, of which it knows nothing. The access point and the phone name the same way. Each message of the handshake that was heard was QoS Data |
| `sleeps` | Nobody touches the phone for two minutes, and the device sends it a datagram each half second. The phone stays on the network and is answered behind that. How long each datagram waited is told by when it went over the air. Nine of ten of those that waited went behind a beacon that had the phone's bit in its TIM |
| `a-stream-to-a-sleeper` | Three times as many datagrams for ten seconds as the device can send, each time to a phone that was left alone before, its own pings beside the last. The phone stays. What of it was acknowledged, and how the phone slept, is told |
| `a-halt-while-it-sleeps` | The network ends while the phone sleeps and comes again, up to three times: the phone comes back by itself and is answered, once at the least. Where it then goes to another network that it knows, that is told and is the case's end |
| `another-start` | The board is reset under the phone, which was left alone before, and serves the same network: the phone is back by itself within two minutes and is answered. Where it goes to another network that it knows, nothing is judged |
| `beside-two-others` | The router, the laptop, asleep between its frames, and the phone at once: a full stream to the phone beside the others' streams. Nobody falls off |
| `finds-the-device` | In an image with the feature `mdns`: the phone's own system finds the device as `oer-echo.local`, three times. Where it finds no such name at all nothing is judged, for whether it asks by multicast DNS is its own affair |

A phone that was not heard to go to sleep judges nothing of its sleep.

```console
cargo hil run access-point-phone --board <board>
```
