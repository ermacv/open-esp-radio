# The laptop's Wi-Fi radio

`oer-lab-laptop` holds the Wi-Fi radio of the laboratory's laptop, the host of the LAB service, for the service, which
alone builds it ([`oer-lab-service`](../service/README.md)). It listens beside a run, is an access point or is the client of one: one at a time.

The stand file names it by the interface that the host has of it:

```toml
[local_station]
interface = "wlan0"
```

Its programs run by the launcher of the one-time setup ([linux-net](../linux-net/README.md#one-time-setup)).

## Its lease

`laptop` is a resource, held exclusively.

- **The grant** marks the radio as the service's (`held-by-the-service`, a directory beside its files).
- **An operation** switches the radio on and takes every interface off it, the host's and what a cut run left.
- **The end**: a client and the credentials of a network that was served gone, the host's interface alone, managed, down
  and without an address, the radio switched off, and then the mark. A radio without our mark is left as it stands.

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
- **Protected beacons** (`LaptopBeacons`), where the network protects its management frames: its group's keys are renewed
  every 30 s, and its address is `PROTECTED_BSSID`, nobody's, so that a beacon may be shown with its MIC. The router's
  radio sends its beacons open, whatever its settings say.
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

## Joining

`LaptopOperation::Join` is the client of an access point until the operation stops, by the same code as the router
([`oer-lab-station`](../station/README.md)): WPA2 or WPA3, an address by DHCP or of its own. `LaptopOperation::Ping` sends
echoes from its address there, beside that operation. `LaptopOperation::Try` tries to join for some seconds, and that it was
refused is its result.

**The host's other ways stay.** The laptop is the stand's wired host too, whose route into the router's station network
goes by the cable. So the client's address has a table of its own: what leaves from that address goes by the radio, and
everything else goes as before.

```console
cargo stand laptop check --security wpa3
```
