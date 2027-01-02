# `oer-lab-router`

The stand's OpenWrt lab router, which serves the stand's access point, and
the SSH that reaches it; the stand file's description of the stand; the
probe of the equipment reached over SSH. Only the LAB service
(`oer-lab-service`) builds against this crate: the service owns the
router's SSH, and its clients reach the router through the service's
operations (`oer_lab_records::router::RouterOperation`). The boards
attached to the host and the hub ports that power them are
`oer-board-device`'s (its `boards`) and `oer-lab-board`'s (its `hub`).

## The stand

- **Boards** on the ports of USB hubs whose port power `uhubctl` switches;
  each board's USB Serial/JTAG serial number is its chip's MAC.
- **The lab router**, an OpenWrt router whose 2.4 GHz radio serves the
  stand's access point (the AP the boards hear and join).
- **The host** on the router's LAN: it reaches the router over SSH with a
  key (no password prompt is ever answered). Its route into `10.231.0.0/24`,
  the router's station network, leads to the router.

## The stand file

`~/.config/open-esp-radio/stand.toml` (or `$OER_STAND_FILE`), one per host,
shared by every checkout. It holds the stand's credentials, so its mode must
be **0600**: any other mode is refused before the file is read. Schema 2,
with made-up values (`cargo stand stand-file convert` rewrites a schema 1
file, keeping its comments):

```toml
schema = 2

[[hub]]
id = "top"
usb2 = "3-8"                 # the hub's USB 2 location (`uhubctl -l`)
usb3 = "4-1"                 # its USB 3 companion
protected = [3]              # optional: ports never switched off
switchable = [1, 4]          # optional: when given, the only ports switched
keeps-power = [2]            # optional: ports that report off but keep power

buttons = { "1" = 1 }        # optional: the hub's touch button of a port

[stand]
id = "made-up-lab"           # the stand's identity, for HIL runs
air = "exclusive"            # a run that uses the air holds all of it

[[board]]
id = "s31-a"
usb-serial = "02:00:00:00:00:01"   # its MAC: how the board is found on USB
chip = "esp32s31"
radios = ["wifi-2g4", "ble"]       # HIL: a subset of the chip's radios
roles = ["dut"]                    # HIL: dut (our image) or peer (ESP-IDF)
reset = ["usb-jtag-rts", "jtag", "power"]   # HIL: the reset ladder, its first the reset into the image

[station]
ipv4 = { mode = "dhcp" }     # HIL: how the stand's station takes its address

[router]                     # the lab router, equipment of the LAB service
kind = "open-wrt"
ssh_target = "lab-router"    # an ssh host or alias with a loaded key
wireless_interface = "phy0-ap0"
radio = "radio0"             # the UCI wifi-device section
ap_section = "default_radio0" # the UCI wifi-iface section of the stand AP
phys = ["legacy", "ht20"]    # the AP modes its radio supports
channels = [6]               # the channels a run may choose for its AP, 1 to 13

[access_point]               # HIL: the board's own AP the station joins
channels = [6]               # the channels and widths a run may choose
widths = ["ht20"]
target_address = "192.168.77.1/24"
client_address = "192.168.77.2/24"

[air_observer]               # HIL: an idle OpenWrt radio observing the air
ssh_target = "lab-observer"
phy = "phy1"
interface = "mon1"

[bluetooth]
adapter = "hci0"             # HIL: the host's Bluetooth adapter

[legacy_bss]
country = "DE"               # HIL: the laptop's non-ERP BSS domain
```

The file holds no credentials: every access point and station of the stand
is managed, and a run generates the SSID and passphrase it sets on both
(`oer_lab_router::credentials`) and never logs or stores them. An SSID
or passphrase an older file still holds is never deserialized.

A board's hub port is not written in the file: it is found on the host
(`oer_lab_board::hub`). The board's USB location in sysfs names its hub and port
(`3-8.3.4.4` is port 4 of hub `3-8.3.4`), and `uhubctl` confirms that the hub
switches power per port and has that port. A port is switched off only when
the one device below it is the board itself (no hub, nothing behind it, and
nothing on the port's USB 3 companion) and the hub's `protected`,
`switchable` and `keeps-power` allow it. An older file's board `port = …` is
ignored with a warning naming the detected port.

Unknown fields are ignored; each consumer deserializes only its fields, and
nothing else is read:

| Consumer | Reads |
| --- | --- |
| boards, flashing, power | `schema`, `[[hub]]`, `[[board]]` |
| the LAB service's router | `[router]`; the run names its channel, one of `channels`, and the SSID is generated per run |
| the stand services and HIL (`cargo stand`, `cargo hil`) | also `[stand]`, the boards' `radios`, `roles`, `reset`, `startup-artifact`, the hubs' `buttons`, `[station].ipv4`, `[access_point]` without credentials, `[air_observer]`, `[bluetooth]`, `[legacy_bss]` |

**Secret** are the generated SSIDs and passphrases, `ssh_target` and the
interface names; and every full MAC address the router reports. They
appear in no message, error, `Debug`, lock file or run log: an SSID is shown
only as its length or as whether it matches, a MAC address only as
`xx:xx:xx:xx:F6:D0`. Channel numbers and UCI section names are shown. Do not
attach run logs, captures or the stand file anywhere.

## The lab router

The router is a lab router: before each HIL run
the tool applies and verifies the selected profile. The profile is
committed and stays; the earlier settings are not restored. Other
`wifi-iface` sections are never changed.

Each step is one script that `ssh -o BatchMode=yes -o ConnectTimeout=5
<ssh_target> sh -s` reads from stdin, so no stand value but the target is in
an argument list; each takes at most 30 s. Values are single-quoted for the
remote shell. Configuration reads are filtered on the router by an allowlist, so keys
(`key`, `sae_password`, `auth_secret`, `wpa_psk_file`, …) never leave it,
and the host refuses any line outside the allowlist. In order:

1. The staged wireless changes, as option paths. Any refuses the run: the
   profile's commit would take them along.

   ```sh
   changes=$(uci changes wireless) && printf '%s\n' "$changes" | sed 's/=.*//'
   ```

2. The wireless configuration: only `wifi-device` and `wifi-iface` section
   lines and the options `device`, `mode`, `disabled`, `hidden`, `ssid`,
   `band`, `hwmode`, `channel`, `htmode`, `beacon_int`, `country`, `encryption`,
   `ieee80211ax`, `ieee80211r`, `ieee80211w`, `wpa_group_rekey`, `rsn_override`, `ht_coex`,
   `noscan`. `<radio>`
   must be a 2.4 GHz `wifi-device` (`band='2g'`, or `hwmode` `11b`/`11g`),
   `<ap_section>` a `wifi-iface` of it in mode `ap`, and no other enabled
   `wifi-iface` of the radio may carry the stand's SSID (the refusal names
   those sections only).

   ```sh
   config=$(uci show wireless) && printf '%s\n' "$config" | grep -E '^wireless\.[^.=]+=(wifi-device|wifi-iface)$|^wireless\.[^.=]+\.(device|mode|disabled|hidden|ssid|band|hwmode|channel|htmode|beacon_int|country|encryption|ieee80211ax|ieee80211r|ieee80211w|wpa_group_rekey|rsn_override|ht_coex|noscan)='
   ```

3. The regulatory domain of the radio's UCI `country`, set and looked for
   ten times, a second apart: a freshly booted router keeps the world domain (`00`,
   channels 12 and 13 `no IR`) until a radio starts with its country.

   ```sh
   iw reg set <country> && attempt=0 && until iw reg get | grep -q '^country <country>:'; do attempt=$((attempt + 1)) && test "$attempt" -lt 10 && sleep 1 || exit 1; done
   ```

   Then the radio's channels in its regulatory domain: the profile's channel
   must be offered at 2.4 GHz and be neither `disabled` nor `no IR`.

   ```sh
   phy=$(ubus call iwinfo phyname '{"section":"<radio>"}' | jsonfilter -e '@.phyname') && test -n "$phy" && info=$(iw phy "$phy" info) && printf '%s\n' "$info" | grep -E '^[[:space:]]*\* [0-9]+(\.[0-9]+)? MHz \['
   ```

4. The profile: the stand's channel in the profile's mode (`NOHT`, `HT20`, `HT40-`,
   `HT40+`, `HE20`, `HE40`), a 100 TU beacon interval, the radio enabled; the stand's SSID on the AP section, enabled, not
   hidden. The lower-MAC profile leaves encryption unchanged. Keys are write-only: WPA2 station sets its generated
   passphrase through the script on stdin; no configuration read returns it.

   ```sh
   uci set 'wireless.<radio>.channel=<channel>' && uci set 'wireless.<radio>.htmode=HT20' && uci set 'wireless.<radio>.beacon_int=100' && uci set 'wireless.<radio>.disabled=0' && uci set 'wireless.<ap_section>.ssid=<ssid>' && uci set 'wireless.<ap_section>.disabled=0' && uci set 'wireless.<ap_section>.hidden=0' && uci commit wireless && wifi reload
   ```

5. The configuration again (the script of step 2): the committed values
   are the profile's, and the stand's SSID is on exactly one enabled
   `wifi-iface` of the radio.

   ```sh
   config=$(uci show wireless) && printf '%s\n' "$config" | grep -E '^wireless\.[^.=]+=(wifi-device|wifi-iface)$|^wireless\.[^.=]+\.(device|mode|disabled|hidden|ssid|band|hwmode|channel|htmode|beacon_int|country|encryption|ieee80211ax|ieee80211r|ieee80211w|wpa_group_rekey|rsn_override|ht_coex|noscan)='
   ```

6. The AP interface, up to 16 times 2 s apart (30 s), until it is an AP on
   the profile's channel, `width: 20 MHz` (or `width: 40 MHz` with
   `center1` 10 MHz on the secondary's side), with the stand's SSID; else the
   run is refused with the last reason. Its `addr` is the stand's BSSID.

   ```sh
   info=$(iw dev '<wireless_interface>' info) && printf '%s\n' "$info" | grep -E '^[[:space:]]*(addr|ssid|type|channel) '
   ```

A second run against a router already in the profile sends the same
scripts; nothing changes and the checks pass the same.

One process at a time drives the router: the one holding the arbiter's
lease on its claim.

## Isolated station network

The neutral `station` module owns the network used by WPA2 station. Its deployed UCI,
bridge and lease-file identifiers remain stable across runs.

The station profile assigns the selected BSS to an isolated `10.231.0.0/24` network, with
OpenWrt at `10.231.0.1` as DHCP server, DHCP router and the sole ping endpoint.
The existing LAN, its management address and all other network sections are
preserved. A non-default route overlapping this subnet or staged changes in
wireless/network/dhcp/firewall refuse the profile before applying it.

The profile replaces only these named station sections and changes the selected
wireless radio/BSS. These are the complete settings it owns:

| Section | Settings |
| --- | --- |
| `network.oer_station_device` | Empty bridge, no physical ports, `bridge_empty=1`, IPv6 disabled |
| `network.oer_station` | Bridge device, static `10.231.0.1`, netmask `255.255.255.0`, `delegate=0`, `defaultroute=0` |
| `dhcp.oer_station_dns` | Dedicated dnsmasq, bound only to station and excluding loopback; `nonwildcard=1`, `port=0`, `localuse=0`, `noresolv=1`, `nohosts=1`, `readethers=0`, `authoritative=1`, lease file `/tmp/oer-station.leases` |
| `dhcp.oer_station` | station interface and dnsmasq instance, start 100, limit 100, lease 15 minutes, `force=1`, `ignore=0`, DHCP option 3 = `10.231.0.1`, option 6 suppressed; RA, DHCPv6 and NDP disabled |
| `firewall.oer_station` | station network/bridge only, input REJECT, output ACCEPT, forward REJECT, IPv4/IPv6 masquerade disabled |
| `firewall.oer_station_dhcp` | Accept IPv4 UDP 68→67 from station to OpenWrt |
| `firewall.oer_station_ping` | Accept IPv4 echo requests from station only to `10.231.0.1` |
| `firewall.oer_station_out`, `firewall.oer_station_in` | Reject all forwarding out of and into station, placed first among configured rules |
| `firewall.oer_station_host_out`, `firewall.oer_station_host_in` | Only when the run names a host (`forward_host`): accept IPv4 UDP, TCP and ICMP from station to that host and back, placed before the rejections |
| Selected radio | Stand channel in the run's mode (`htmode`, `ieee80211ax`), `ht_coex`, `noscan`, a line of `hostapd_options` for each setting that OpenWrt has not, beacon interval 100 TU, enabled |
| Selected BSS | Generated SSID, enabled, visible, the run's security with CCMP, station network, client isolation enabled |

There are no forwarding sections, NAT, LAN/WAN bridge ports or external DNS
service in the station configuration. The firewall is validated and reloaded before
the network is loaded. Network reload adds the station definitions without restarting
LAN; only station is brought up explicitly. Wireless is committed and the selected
radio is cycled to recreate its AP on the new bridge. Firewall is reloaded
with the active station device before verification; dnsmasq is reloaded after the
addressed bridge contains exactly the selected BSS. Runtime checks verify the bridge address and membership, firewall reject
rules and running DHCP instance. SHA-256 of every non-station network section must
be unchanged. Generated SSIDs and interface names remain redacted in evidence.

`station::network::serve_dhcp` (the LAB operation `StationDhcp`) stops the
applied network's DHCP server or has it serve again: it sets
`dhcp.oer_station.ignore` (`1` stops, `0` serves), commits `dhcp`, reloads
dnsmasq and reads the option back. It is refused before a station profile
applied the network, and while `dhcp` has staged changes the commit would
take along. Nothing else changes: the AP, the bridge, the firewall and the
lease file stay. A later station profile renders the network again, serving.
The network's verification (`VerifyNetwork`) checks the network as rendered,
serving DHCP, so it fails while the server is stopped.

`station::network::serve_names` (the LAB operation `StationNames`) has that server answer questions of names too, or takes
it away again. It knows one, `oer-router.test`, which is the router's address there and holds for 90 seconds; of any other in
`test` it says that there is none, and one of anywhere else it refuses, as it asks nobody. A lease names it as the server of
names (option 6) from then on. It hears them on port 10053: port 53 of every interface is the router's own server's, which is
not touched, and a rule in a table of its own, `oer_station_names`, brings what a station asks of port 53 there. What it sets
beside that is in the sections above and in `firewall.oer_station_names`; the operation takes all of it away, and so does
the next station profile after a run that was cut. It is refused as `StationDhcp` is, with staged changes of `firewall` too.

`station::network::unreach` (the LAB operation `StationUnreached`) has the router
drop, without a word, what it would carry to one address of the station network
and from it: for the host that station has gone, and for the station the host. The
rules are a table of their own, before `fw4`'s chain and none of the router's
configuration. The address stands in a set with a time limit, two minutes at the
most, so the kernel ends the drop by itself, also where the service that asked is
gone. `reach` (`StationReached`) takes the table away and reads back that it is
gone; the next profile takes away one that was left.

The DHCP instance uses OpenWrt's [per-instance DHCP
configuration](https://openwrt.org/docs/guide-user/base-system/dhcp_configuration#multiple_dhcpdns_serverforwarder_instances).

## The router as a client

`RouterOperation::Join` makes the router's radio the client of an access point until the operation stops
([`oer-lab-station`](../station/README.md)), on an interface of its own beside no other setting of the router's. Nothing of
it is in the router's configuration, and the lease's end takes away what a cut run left.

With `forward_host` it carries that host's traffic: what the host sends to `10.231.0.2`
(`ACCESS_POINT_OVER_THE_ROUTER`) reaches the access point as from the router's client, and the answers come back.

- **Nothing goes by the cable alone.** No machine has that address. The host's route into the station network leads to the
  router, and from there the only way to the access point is the radio.
- **Every port and protocol of IPv4 is carried**, and the host needs no setting for it: SSH to the router is another
  address.
- **It begins with the host.** An access point's own first packet to the host has no way.

The rules are a table of their own (`oer_client`) and two rules in the forwarding chain of the router's firewall, known by
their comment. `nft` takes all of them or none. A reload of the firewall drops the two; nothing reloads it meanwhile.

`RouterOperation::JoinMany` does it with up to fifteen clients of the one radio, and `LeaveOne` has one of them leave. What the
host sends to `10.231.0.2` and the addresses behind it goes by the first client and those behind it: each packet is marked as it
comes, and goes by the table of routes of its client. Their rules are another table (`oer_clients`).

```console
cargo stand router check --security wpa3 --format ht40
```

## What the access point sends by

Two operations hold something of the running access point until they are stopped, and need the router alone
([`station/held.rs`](src/station/held.rs)):

- `HoldRate`: the stations of a format get one rate, HT MCS 0 to 7 or HE-MCS 0 to 11 with a guard interval, in place of
  what the radio's firmware would choose. So a loss at a rate is told from the choice of it.
- `LimitPower`: the radio sends nothing above 1 to 20 dBm, its beacons among it. The operation reads the power before,
  stands only once the radio says the limit, and fails where the power behind it is not that from before.

Neither lies in the configuration. The end of a lease gives back what a cut operation did not: the interface's next start
has every rate, and the radio, which would keep a limit without an interface, is told to have its own power.

`CountSharedPpdus` counts meanwhile ([`station/shared.rs`](src/station/shared.rs)): the HE PPDUs that the radio sent, and
those that a Trigger of its had stations send, all of them, and of these the ones of several users by spatial streams
(MU-MIMO) and by resource units (OFDMA). The radio's driver counts while it is told to, which the operation's end and the
lease's take back. A Trigger that no station answered is in no count.

## The station profile

`router::Profile::station` uses the isolated station network above and sets only the
selected radio and BSS, by `RouterOperation::ApplyStationProfile`:

- **Format and width**: no HT, HT or HE; 20 MHz, or 40 with the secondary above or below. OpenWrt chooses
  the side of an HE network by itself, above on channels 1 to 6; the other one is refused.
- **Security**, always CCMP, without FT:

  | `RouterSecurity` | `encryption` | `ieee80211w` | `rsn_override` |
  | --- | --- | --- | --- |
  | `Wpa2(Off)`, `(Offered)`, `(Required)` | `psk2+ccmp` | 0, 1, 2 | 0 |
  | `Wpa3` | `sae+ccmp` | 2 | 0 |
  | `Wpa2AndWpa3`, overriding `Without` | `sae-mixed+ccmp` | 1 | 0 |
  | overriding `With` | `sae-mixed+ccmp` | 1 | 1, OpenWrt's own default |
  | overriding `Alone`: the RSN element has the pre-shared key alone | `sae-mixed+ccmp` | 1 | 2 |

  With the transition `Over` the network says so to each station of WPA3. OpenWrt has no setting for it: it goes into
  `hostapd_bss_options` as `transition_disable=0x01`.
- **A password with an identifier** (`password_identifier`), of a network that has SAE: 1 to 32 letters, digits, `.`, `_`
  and `-`. `hostapd_bss_options` get `sae_password=<password>|id=<identifier>` and `sae_pwe=1`, hash to element alone; the
  password goes there as the key does, by `uci batch` on stdin. The network keeps its passphrase beside it, for WPA2 and
  for a station that names no identifier.

- **Others on its channels** (`RouterCoexistence`): `Ignored` is `ht_coex=0` and `noscan=1`, for figures of throughput.
  `Heeded` is `ht_coex=1`, `noscan=0`, without which this `hostapd` reads no report, and the seconds between two
  scans, for which OpenWrt has no setting: they go into `hostapd_options` as `obss_interval=N`.
- **What an HE network demands of each station** (`HeBasicSet`): HE-MCS 0 to 7, 0 to 9 or 0 to 11 of one stream, or
  0 to 7 of each of eight, a field of all zeroes that the router does not meet itself. OpenWrt
  has no setting for it: `he_basic_mcs_nss_set=N` goes into `hostapd_options` too.
- **A network that it tells of** (`told`, a name, a passphrase and a security of its own; of an HE network alone, for OpenWrt
  writes the radio's word for no other): the two are a set of two BSSIDs, and the profile's network sends one beacon for both
  (IEEE Std 802.11-2024, 11.1.3.8). It is the section `oer_told` with the interface `oer-told`, in the same isolated network,
  and the radio's `mbssid=1`. The two come by one commit; the next profile, the end state and a run behind one that was cut
  take both away, and a radio's `mbssid` without our section is left as it is. `EndToldNetwork` ends it alone, and the profile's network goes on.
- `wpa_group_rekey=30` for the run's GTK-change gate.

Before anything is set, `router::admit` refuses a mode that the stand file's `phys` (`legacy`, `ht20`, `ht40`, `he20`,
`he40`) or the radio does not have, and a radio whose `hostapd_options` or a network whose `hostapd_bss_options` hold a line that is not ours: one of
ours is what a cut run left. The end state after a lease takes ours away and leaves another's.

After the interface is up, `router::runs` holds the running program's file against the profile, since OpenWrt makes it by
rules of its own: the lines of the format, the width, the security and the neighbours, and no others, leave the router.

`StopAccessPoint` takes the radio down (`wifi down`; `hostapd` tells the stations) and `StartAccessPoint` brings the
applied network up again as it was. Both end once the interface shows it.
`VanishAccessPoint` takes the interface alone down (`ip link set dev <interface> down`), so the stations are told nothing;
`StartAccessPoint` has it back too.

These lab settings are committed without restoration. The [OpenWrt wireless
options](https://openwrt.org/docs/guide-user/network/wifi/basic) define the encryption and PMF values.

Generate both SSID and passphrase for each run with `credentials::ssid`
and `credentials::passphrase`. The passphrase must be 8–63 printable ASCII
bytes. **Keys are write-only:** the key is sent in the SSH script on stdin,
then in a quoted heredoc to `uci batch` on stdin. Neither the local SSH
command nor the remote UCI command receives the key in argv. Shell tracing
is disabled. The batch must succeed with empty diagnostics, since UCI batch
mode does not propagate individual command failures; diagnostics are forwarded
to stderr on failure. A station run records each router command, exit code or terminating
signal, stderr and transport/read error through `ssh::CommandLog`. The run's
generated SSID/passphrase, SSH target, AP interface and station MAC are redacted
before recording. Configuration stdout is never logged. The profile,
quoted key, script, generated credentials and random-source buffers are
zeroized when dropped. Configuration reads admit the security/rekey options
above and continue to exclude every key option; the key is never read back.

`station_wpa2::deauthenticate` takes the selected AP interface and a typed `Mac` for
the station. It calls the router's own hostapd ubus object
(`ubus call hostapd.<interface> del_client` with the station address, reason 2,
`deauth` and `ban_time` 0) through the stdin script; OpenWrt ships no
`hostapd_cli`. A nonzero exit is an error with its status and stderr, and both
also use the same redacted command log. Callers hold
router and exclusive air ownership for the complete run.

`station_wpa2::refresh_neighbor` (`RouterOperation::ForgetStation`) checks native `ip` availability, then reads only the
station's neighbor entry on the isolated bridge. An absent entry is already
the required state and is recorded without deletion. A present entry is
deleted, then read again: even a nonzero deletion status requires an observed
absence before success. A missing/unusable command or retained entry stops
the run with command diagnostics. The ongoing measured ping supplies the
next broadcast ARP; only a decoded request under the new GTK and its station
reply correlated to protected air frames satisfy the group key change gate.

Streaming router observers retain stderr and completion status on normal
finish and early drop. Diagnostics are bounded to 128 KiB; overflow/read or
encoding errors explicitly invalidate the observation and retain the captured
prefix. No observer silently discards its diagnostics.

## The second router

The stand's second OpenWrt box, `[air_observer]` of the stand file, listens to the air, and is an access point for a case that asks
(`second`, `Operation::SecondRouter`). It has Wi-Fi 5 with a firmware of its own: a foreign access point with HT, and none with HE. The
service changes the roles and no case does: it silences the first router's radio, serves, and leaves the box a listener.

**Its stations have a network of their own**, `10.233.0.0/24`: a bridge without a port of the wire, an address server on that bridge
alone, and a way to the one host that asks. The host reaches them by a route over the box's wired address, and no address is
put in another's place. So the wire carries plain IP between that host and the box, and nothing that a station sends to all.
A station reaches nobody else: the rest is dropped by rules of the box's packet filter that bear our mark.

**It has one known state, which a restart gives too.** All of it is in the box's memory: an interface, a bridge, rules, three programs
and a directory in `/tmp`. The operation's end takes it down by one script (`end_script`), the end of a lease and the service's start
do so again and refuse the box where something is left, and this host's route goes with it. **Without this host the box does it by
itself**: the service says every ten seconds that it is there, and a minute without that runs the same script. Both were seen on 2026-12-31: with the
box serving, no broadcast, no address request and no tag of its stations' network was on the wire at this host; and with this
host cut off from it the box was in its known state within 60 s.

| Seen on 2026-12-31 | So |
| --- | --- |
| A frame with a VLAN tag that goes in at one port of the first router comes out at the others: 9 of them reached the laptop on the port beside, though the tag's interface was on the one port alone. Its switch passes them on without the processor | the stand sends no tagged frame |
| An interface for a tag on the second box's wired port cut the box off at once, until it was restarted | no tag is put on a port of either router |
| Behind that nothing that the laptop sent to the box alone arrived, though its broadcasts did and the box's frames came back, for as long as the box had its own wired address. The way opened with another address of the box, which it keeps until it is restarted | the first router's switch may remember an address at the wrong port, and not forget it: the first router is restarted then, or the box has another address |
| As its network widens from 20 to 40 MHz, it sends every station that is in it OFDM at 24 Mbit/s from the beacon that says so on, and says 24.0 MBit/s of them itself: the device and the laptop alike, before either sent anything at 40 MHz. Both have HT of 40 MHz once they join again | a figure of its rates is taken of a network whose width stands, by a station that joined it so |

`kmod-netem` is installed on the box: a case may ask for a way that is longer by up to 200 ms.

```console
cargo stand observer serve --channel 13 --width ht40-below --coexist 10 --delay 20 --seconds 60
```

## Stand notes

Facts of the stand's Linux hosts, from stand use 2026-09 to 2026-10 (records
outside this repository). `oer-lab-router` does not use them.

### NetworkManager and the host radio

Linux fixtures (station, monitor, legacy BSS) own the host's Wi-Fi
interface, so NetworkManager must leave it. Permanently, in
`/etc/NetworkManager/conf.d/oer-unmanaged.conf`:

```ini
[keyfile]
unmanaged-devices=interface-name:wlan0
```

`nmcli -t -f DEVICE,STATE device` then shows `wlan0` as `unmanaged` (or
not at all); `cargo stand doctor` checks both. The setting cannot be
overruled: it holds for every netdev named `wlan0`, also one a fixture
recreates, so NetworkManager neither claims nor reconnects it and a fixture
changes nothing of NetworkManager's. A reconnect between `ip link set down`
and the nl80211 type or channel change would give `EBUSY` and leave a
monitor interface without a channel.

### hostapd (Linux access point fixture)

- hostapd 2.12, pinned by SHA-256, with OpenWrt's `300-noscan.patch`
  applied unmodified.
- `noscan=1` only for a forced HT40 BSS; every other profile uses
  `noscan=0`. `noscan` skips the initial OBSS scan and all later
  coexistence actions; `ht_coex=1` stays explicit, since `ht_coex=0` alone
  does not skip the initial scan.
- Profile skeleton (SSID written as `ssid2=` hex; the passphrase never on a
  command line):

  ```ini
  interface=wlan0
  driver=nl80211
  ctrl_interface=<dir>
  noscan=<0|1>
  ht_coex=1
  auth_algs=1
  wpa=2
  wpa_key_mgmt=WPA-PSK
  rsn_pairwise=CCMP
  ```

  DSSS: `hw_mode=b`, `supported_rates=10 20 55 110`, `basic_rates=10 20`,
  `wmm_enabled=0`. HT: `hw_mode=g`, `ieee80211n=1`, `wmm_enabled=1`,
  `ht_capab=[SHORT-GI-20]`, or `[HT40+][SHORT-GI-20][SHORT-GI-40]` (channel
  ≤ 9) / `[HT40-]…` (channel ≥ 5).
- A distribution hostapd may lack `CONFIG_DEBUG_FILE`: run it with `-d` in
  the foreground (`setsid stdbuf`) to keep the scan and coexistence
  decision in the log, and wait for `ENABLED` on the control socket.
- On OpenWrt, `beacon_int` and `dtim_period` were set as temporary UCI
  options and checked in hostapd's generated configuration.
- Repeated AP stop/start on the host's iwlwifi left a firmware peer context
  that put nothing on air; recreating the managed wdev
  (`iw dev wlan0 del`, `iw phy <phy> interface add wlan0 type managed`)
  cleared it.

### mt76 (OpenWrt router radio)

- A second, managed interface on the AP radio inherits the AP's address;
  mt76 creates the wdev but refuses to bring a duplicate address up. Give
  the client a locally administered address.
- Interface names are at most 15 bytes (IFNAMSIZ − 1); a longer one fails
  in nl80211 with "Attribute failed policy validation".
- Measured 2026-10-04/05: an OpenWrt mt76 client against the AP ran at
  HT40 MCS7, 135 Mbit/s; the laptop's iwlwifi client at 150 Mbit/s.

### wpa_supplicant (Linux station fixture)

- Wait (up to 2 s, polled every 20 ms) for the previous daemon to exit
  before starting one on the same interface; racing it gave an intermittent
  20 s scan with no frame sent.
- NetworkManager's global supplicant lives in `/run/wpa_supplicant`: use a
  private `ctrl_interface=DIR=<dir>`, a directory of the operator's. The
  permanent `unmanaged-devices` keeps `wlan0` out of the global one.
- Global options `p2p_disabled=1` (a P2P wdev raced teardown on the Intel
  PHY), `mac_addr=0`, `preassoc_mac_addr=0` (no randomization); network
  block `disabled=1`, `key_mgmt=WPA-PSK`, `proto=RSN`, `pairwise=CCMP`,
  `scan_freq=<freq>`; for non-HT also `disable_ht=1`, `disable_vht=1`,
  `disable_he=1`. Before a run: `iw dev wlan0 set power_save off`.
- The passphrase never goes into argv (`/proc` shows it); Arch's
  `wpa_passphrase` needs a terminal even with piped input.
- Before signalling a stored PID on the router, check that it still
  belongs to `wpa_supplicant`.


`station::station` reads only the selected target's association flags.
`station::link::link` (the service's `station-link` operation) reads the
selected target's link as the AP's driver reports it: `iw dev <ap> station
get` without the line that names the station (byte, packet, retry, failure
and drop counters, air time each way, the average signal and the rates of
the last frames each way, parsed into format, MCS, streams, width and
guard interval), `iw dev <ap> info`'s channel line (channel, frequency and
width), the in-use block of `iw dev <ap> survey dump` (active, busy,
receive, BSS receive and transmit time, noise), the station's per-TID
queues (mac80211's `stations/<mac>/aqm` debugfs file) and the radio's own
queue (the phy's `aqm` file), each file when it is readable. Directions are
the AP's. A known line the host cannot read refuses the observation; a value
the driver does not report stays absent.

The two `aqm` files are kept verbatim (`raw`: the read's time, the header
line, the rows) beside typed values. Fields are found by the names of the
file's own header line, never by position: a column or name the host does
not know stays in `raw` and is listed as unknown, a known one the file lacks
is listed as missing, and neither is a value. Each typed value carries what
it counts, its unit (`packet`, `byte`, `operation`, `flow`), its kind
(counter, level, setting), its scope (`station`, `station-tid`, `radio`) and
the router's boot clock (`/proc/uptime`) just before its read. The meanings
are those of mac80211 in backports v6.18.26, the router's
`kmod-mac80211-6.12.94.6.18.26`:

- a TID's `overlimit` counts drop operations, not packets: one operation
  drops up to 32 packets of the radio's fattest flow and adds one;
- a TID's `tx-packets` counts dequeues from the queue, not transmissions;
- the radio file prints `fq->overmemory` as `fq_overlimit` and
  `fq->overlimit` (every drop operation) as `fq_overmemory`;
- the radio's values are every station's and never one station's.

The record (`StationLink`, its rates, survey and queues) is the client
protocol's answer type, `oer_lab_records::station_link`: this crate
runs the commands and parses their text into it. The records'
`station_link::queue::window` takes two such reads: each value's change, or
why there is none (a read lacks it, the router's boot clock went back
between the reads, the station associated again, its association time is
missing, a counter went back by a reset or a 32-bit wrap). Equal clock
readings stand: the clock steps 10 ms. Its balance takes the station's `tx packets` (every TID) less every
TID queue's dequeued, CoDel-dropped and backlog-change packets, TID 0 whole;
the remainder is not attributed, and it stays open when a term is not the
window's. No packet count of overlimit drops exists.
`station::airtime` reads the AP radio's airtime queue limits (mac80211's
AQL) per access category and the total threshold from the PHY's debugfs,
and one station's own limits and pending airtime from its `aql` file; it
writes one category's limits into `aql_txq_limit` and confirms them by
reading back, and restores every category to mac80211's defaults. AQL holds
frames in mac80211's queue and never drops one.
`monitor::capture` ([`oer-lab-capture`](../capture/README.md)) creates the monitor interface `oercap0` on the AP
radio's PHY, still down; turns IPv6 off on it alone through its own
`/proc/sys/net/ipv6/conf/oercap0/disable_ipv6` and reads that back, so
the kernel sends nothing of its own on it; brings it up on one channel at
its width, and reads back what the radio took: another channel, another
width or another side of the secondary refuses the capture; and streams
`tcpdump -Q in -y IEEE802_11_RADIO -s <octets> -w -` into a sink until it
cancels. It keeps the first octets of each frame, 128 where nobody asks for
more: the headers, whatever the frame's length. A cancelled capture goes on
for a second and a half, since `tcpdump` takes frames from the kernel in
blocks that go up when they are full or a second old, and loses the one that
is open at its stop. So what came before the ask is in the stream; its report
says from when until when it surely listened, by the router's own clock
(`ucode`), which stamps the frames, how long it went on, the channel, width and centre as the radio said
them, and the three counts of `tcpdump` as numbers. A capture without its
counts fails. Once `tcpdump` says it listens (its stderr's `tcpdump: listening
on …` line) the sink hears the readiness, before the stream's bytes after
it; a direction `tcpdump` cannot set ends it before that line. `-Q in`
makes libpcap drop what the Linux packet socket marks `PACKET_OUTGOING`
(the host stack's own transmissions through the interface); it does not
remove every copy of a transmitted frame, since mac80211 delivers a
radio's transmitted frames to its monitors with their TX status as
received packets. A pcap records no direction, so the capture cannot
show which of its frames the router sent. It refuses before any change when an
interface of that name exists anywhere on the router or the radio's PHY
has any interface: it takes over nothing it did not create. From the
creation on, every ending (a failed creation, IPv6 change, bring-up, start or readiness, a
cancellation, a refused write, the process's own end) stops the process
by its PID; drains its stream to the end within 10 s (into the sink after
a cancellation, so the pcap's tail is kept; otherwise discarding and
counting); waits for its exit within 10 s; stops the stream's reader and
joins it: the reader waits in `poll` on its source and on a stop pipe it
alone reads, so dropping the channel's receiving end (a blocked send
fails) and the stop pipe's writing end (`poll` wakes) ends it whatever its
source does, and it is never detached; confirms the process gone on the
router; removes the interface and confirms that on the router. Every wait
is bounded on an injected clock (the host's in the service; the tests
drive a manual one on events). Each step
runs whatever the one before returned and keeps its own result. The
capture succeeds only when it was cancelled, its stream ended in the
bound with nothing discarded, `tcpdump` exited with success, the reader
ended without an error, the interface is gone and `tcpdump`'s stderr was
read whole (a read error, a bound or UTF-8 failure, or a panic of its
reader fails the capture, keeping the prefix read). The pcap bytes go to
the sink alone; `tcpdump`'s stderr goes into the report or the error.
`station::lease` reads its DHCP address and what is left of its lifetime, or
that it has no end, from the isolated lease file. `station::stream::Capture::start_peer` observes peer-originated ICMP
requests and DUT replies; a complete capture requires every pair and clean
capture statistics. The departure observer counts fresh hostapd events.
`station::ping` returns native ping counts, every reply's sequence/RTT/duplicate
marker and the reported RTT summary, parsed on the host without an `awk` filter.
Only numeric observations are retained. Both iputils and BusyBox formats are
accepted; missing RTT statistics stay absent and malformed observations return
typed parse errors. Times are exact to the microsecond.
