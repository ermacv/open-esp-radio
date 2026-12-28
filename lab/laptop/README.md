# The laptop's Wi-Fi radio

`oer-lab-laptop` holds the Wi-Fi radio of the laboratory's laptop, the host of the LAB service, for the service, which
alone builds it ([`oer-lab-service`](../service/README.md)). It listens beside a run, or is an access point: one at a time.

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
- **The end**: the credentials of a network that was served gone, the host's interface alone, managed, down and without an address, the radio switched off, and then the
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

## Serving

`LaptopOperation::Serve` is an access point until the operation stops, by our own `hostapd`
([its recipe](../linux-net/hostapd/README.md)) and with the lease holding the air:

- **HT**, 20 or 40 MHz, joined by the router's `RouterSecurity`; the laptop is `10.232.0.1`, gives addresses by DHCP and
  answers a ping. It knows no way on: a station's traffic ends here.
- **802.11b**, a neighbour for others, which carries nothing.
- **Others on its channels** (`LaptopCoexistence`): ignored; heeded, by a scan of its own before it is 40 MHz wide and by
  its stations' reports; or heeded by the reports alone, for the one run that has to begin at 40 MHz beside the
  neighbours of the house.

Its result says how wide the network came up and how wide it was at its end. It serves on the interface that the stand
file names, made anew, since the host's NetworkManager leaves that name alone and takes any other.

```console
cargo stand laptop serve --channel 13 --network ht40-below --coexist 30 --unscanned --seconds 60
cargo stand phone check --laptop --security wpa3
```
