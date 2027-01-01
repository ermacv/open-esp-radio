# ESP32-S31 vendor station by its speed

This ESP-IDF application turns an ESP32-S31 board into a vendor Wi-Fi station that sends and receives datagrams and streams as
fast as it can, so that what the open station carries is held against the vendor's driver and IP stack on the same board and the
same air. The scenario [`station-gate-vendors`](../../../hil/scenarios/station-gate-vendors/README.md) drives it. The radio starts
only on `JOIN`.

Its settings are those of the SDK's own example for speed, `examples/wifi/iperf`, for this chip
([`sdkconfig.defaults`](sdkconfig.defaults) says which two are not taken), so its IP stack runs on hart 1, its hot code lies in the
SRAM and its windows have 64 frames. The sum of a UDP datagram that comes is not checked (`CONFIG_LWIP_CHECKSUM_CHECK_UDP`, off by the
SDK's default and in the example). [`../esp32s31-wifi-speed-32`](../esp32s31-wifi-speed-32) is the same program with the open
station's windows of 32. What it has in common with the [receiver](../esp32s31-wifi-udp-rx/README.md), the console and the join, is
that one's `main/station.c`.

```console
cargo fw idf build wifi-speed-peer
cargo fw idf build wifi-speed-32-peer
```

## Line protocol

As the receiver's: each line of an answer starts with `@`, and each command is answered by `@OK <command>` or `@ERR <command>
<reason>`. At start it prints `@READY protocol=1 target=esp32s31 app=wifi-speed window=<frames>` and `@ADDR <its address>`.

| Command | Effect |
| --- | --- |
| `SYNC` | Print `@READY` and `@ADDR` again |
| `JOIN <channel> <format> <power> <ssid> <passphrase>` | As the receiver's. By channel 0 every channel is looked at. `@JOINED` has `took_ms`, from the connect to the address |
| `LEVEL` | As the receiver's |
| `GO udp-in <ms>` | Count the datagrams that come to port 5001, for so long from the first |
| `GO udp-out <ms> <address> <port>` | Send datagrams of 1 472 octets there from port 5001, as many as the stack takes. One that it has no memory for goes again a tick later |
| `GO udp-both <ms> <address> <port> [<kbit/s>]` | Send so, at a pace where one is named, and count what comes to port 5001 meanwhile: `came` and `came_octets` of the report. `udp-out` takes a pace too |
| `GO tcp-in <ms>` | Take one connection on port 5001 and read it to its end |
| `GO tcp-out <ms>` | Take one and send for so long, then end it |
| `REPORT` | Wait for the end of the measurement: `@LINK state=<state> disconnects=<n>` and `@MOVED way=<way> datagrams=<n> octets=<n> next=<n> refused=<n> came=<n> came_octets=<n> us=<n> idle0_us=<n> idle1_us=<n>` |

One measurement runs at a time. The first four octets of a datagram are its number, and `next` is the one behind the highest.
`refused` are the datagrams that the stack had no memory for, and `idle<h>_us` is how long hart `<h>` ran its idle task, by
FreeRTOS's own count, which costs a read of a timer at each switch. Datagrams and streams to port 7 come back at all times.
