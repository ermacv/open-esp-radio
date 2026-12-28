# The laptop's Wi-Fi radio

`oer-lab-laptop` holds the Wi-Fi radio of the laboratory's laptop, the host of the LAB service, for the service, which
alone builds it ([`oer-lab-service`](../service/README.md)). It is an ear beside a run: a client or a listener, never both.

The stand file names it by the interface that the host has of it:

```toml
[local_station]
interface = "wlan0"
```

Its programs run by the launcher of the one-time setup ([linux-net](../linux-net/README.md#one-time-setup)).

## Its lease

`laptop` is a resource, held exclusively.

- **The grant** marks the radio as the service's (`held-by-the-service`, beside the state of the helper that hands work),
  and refuses one that hands work now. The helper refuses while the mark stands.
- **An operation** switches the radio on and takes every interface off it, the host's and what a cut run left.
- **The end**: the host's interface alone, managed, down and without an address, the radio switched off, and then the
  mark. A radio without our mark is left as it stands.

## Listening

`LaptopOperation::Listen` (`oer-lab-records`) is the router's `MonitorCapture` in words, output and report, by the same
code ([`oer-lab-capture`](../capture/README.md)). It sends nothing, so it stands beside who holds the air, on a channel
that a lease claims.

**It shows that a frame was sent, and never that none was.** Beside the router's radio, which gave all of 480 frames of
40 MHz twice, it gave 469 and 408, 2026-12-28 (`radio-pair-1798425746574538306`, `radio-pair-1798450593601843147`). The judge
tells what it missed by the answers that it heard.

```console
cargo stand laptop listen --channel 13 --width ht40-below --seconds 10 --output target/air.pcap
```
