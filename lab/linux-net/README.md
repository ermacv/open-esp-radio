# Linux network fixture

`open-radio-net` is the stand host's network helper on `wlan0`: an access
point (`ap`), a station (`client`, `client-dhcp`), a monitor (`monitor`,
`monitor-1|6|11`, `observer`), the return to the managed interface
(`managed`, `stop`), and `identity`, `status`, `kernel-log` and
`capabilities`. It runs from the checkout under the operator: nothing
installs it and nothing of it runs as root. A direct call re-enters
through the launcher, a copy of `setpriv` that raises `CAP_NET_ADMIN`,
`CAP_NET_RAW` and `CAP_NET_BIND_SERVICE` as ambient capabilities for the
helper and every program it starts (`iw`, `ip`, `rfkill`, `hostapd`,
`dnsmasq`, `wpa_supplicant`, `udhcpc`). Its state, its daemons' control
sockets, pid files and leases lie in
`$XDG_RUNTIME_DIR/open-esp-radio/linux-net/`; the private supplicant's
control socket is its `wpa-control/`
(`oer_lab_fixture::linux_net::supplicant_dir`).

While the LAB service holds the radio ([`oer-lab-laptop`](../laptop/README.md)),
every operation that keeps state ends with exit 75: `cargo stand queue` names
the lease.

The helper is restricted to `wlan0`; the capabilities are not: they reach
every interface and every port below 1024 of the host.

Every operation but `capabilities` re-enters through the launcher when its
capabilities are not raised; `capabilities` needs neither the launcher nor
`$HOME` nor `$XDG_RUNTIME_DIR`. A launcher that is missing or not
executable, or one that did not raise the capabilities, ends the helper
with exit 77 and a line naming its path and this README. An operation
reads `$XDG_RUNTIME_DIR` only when it keeps state (`identity` without
`wlan0`, `ap`, `client`, `monitor-1|6|11`, `observer`, `managed`, `stop`),
and checks only the builds it runs: `ap` hostapd, `client` the client
tool, `client-dhcp` the client tool and udhcpc. A missing build ends the
operation with exit 69 and a line naming its path and the command that
builds it. `stop` and `managed` need the client tool only to end a DHCP
session left behind; without it they name it the same way, do the rest of
their work and end with exit 1.

## One-time setup

As the operator, from the checkout root. The helper takes its programs
from the checkout, `target/hil/udhcpc/busybox` and
`target/debug/open-radio-net-client`, and `hostapd` from where its build
puts it ([hostapd](hostapd/README.md)).

```console
install -D -m 0700 /usr/bin/setpriv ~/.local/libexec/oer-net-caps
cargo stand fixture build-hostapd
cargo stand fixture build-udhcpc
CARGO_TARGET_DIR=target cargo build --locked -p oer-lab-fixture-helpers
```

Then once as root:

```console
sudo setcap cap_net_admin,cap_net_raw,cap_net_bind_service+p ~/.local/libexec/oer-net-caps
sudo install -m 0644 lab/linux-net/udev/53-oer-linux-net.rules /etc/udev/rules.d/
sudo udevadm control --reload && sudo udevadm trigger --subsystem-match=misc --subsystem-match=usb
sudo usermod -aG systemd-journal "$USER"
sudo loginctl enable-linger "$USER"
```

- `setcap` gives the launcher its three capabilities, permitted only; the
  launcher raises them ambient. A rebuild of the checkout's programs keeps
  them, since the launcher is not a build output. The home's file system
  must not be mounted `nosuid`, and the caller must not run with
  `NoNewPrivileges=`.
- The udev rules give the group `uucp` (the stand user's group of the hub
  rule) write on `/dev/rfkill`, which `rfkill` opens read-write, and on the
  boards' USB devices (303a:1001), which OpenOCD opens for the chip's
  builtin USB-JTAG (`oer_board_device::openocd`).
- `systemd-journal` reads the kernel's log (`kernel-log`); a member of
  `adm` or `wheel` reads it already. A new group takes effect at the next
  login.
- `enable-linger` keeps `$XDG_RUNTIME_DIR` from boot, without a login.

Daemons of a run from before this setup (root `hostapd`, `dnsmasq` or
`wpa_supplicant`, with pid files in `/run`) are not reached by the
operator's `stop`: reboot once before the first run.

`cargo stand doctor` checks each of them by the right it gives, not by
the file: `/dev/rfkill` and every attached board's USB node open to the
user for reading and writing (access(2); another rule may grant them), the
launcher's capabilities, the journal group and the linger. A stand file that
declares the host's station (`[local_station]`) needs the helper, and a
missing part fails naming its command; any other stand gets a note that
scenarios with the host's own adapter are not available. NetworkManager
leaves `wlan0` to the helper through the stand's permanent
`keyfile.unmanaged-devices`
(`lab/router/stand/networkmanager/oer-unmanaged.conf`); the doctor
checks its effect, `wlan0` unmanaged.

The probe's packet socket needs `CAP_NET_RAW`; it runs through the same
launcher:

```console
~/.local/libexec/oer-net-caps --inh-caps +net_raw --ambient-caps +net_raw -- target/debug/open-radio-probe
```

The builds need Linux, Cargo, a C compiler, make, pkg-config, libnl3 and
OpenSSL development files, curl, tar and patch
([hostapd input](hostapd/README.md)). Neither the builds nor the setup
discover or assign adapters, change network state, start hostapd, reset
rfkill, open serial or SSH, flash a DUT or transmit RF. Those effects belong
to explicit fixture checks and the scenarios that lease the station.

## Station contract

The `client` operation accepts one JSON profile on stdin: SSID bytes as
`ssid_hex`, `security` (`open` or `wpa2`), `passphrase` (absent for open),
`frequency_mhz`, `phy` (`ht` or `non-ht`), and `ipv4` (`mode` is `none`,
`static` with `address` as CIDR, or `dhcp`). It prepares the private
supplicant with its network disabled. The host subscribes to the private
control socket before enabling that network.

The foreground `client-dhcp` operation maintains the station lease and
prints decoded lease state. Its stdin accepts `status`, `ping` and
`disconnect`. Ping sends 100 echoes at one-second intervals to the DHCP
router, while the station also answers the router's reverse ping. The
session closes on disconnect, EOF, cancellation or its bounded lifetime,
releasing its DHCP child and removing the station IPv4 configuration.
`stop` also removes station IPv4 state. The interface remains excluded
from NetworkManager throughout fixture ownership.

Example profile (fictitious SSID):

```json
{"ssid_hex":"4c6162","security":"open","frequency_mhz":2437,"phy":"ht","ipv4":{"mode":"dhcp"}}
```

Send the profile over stdin to `lab/linux-net/open-radio-net client`.
After association, start `lab/linux-net/open-radio-net client-dhcp`
with piped stdin/stdout. It emits one JSON object per line:

```json
{"event":"bound","lease":{"address":"192.0.2.8","prefix":24,"router":"192.0.2.1","server":"192.0.2.1","obtained_at":1000,"expires_at":4600}}
{"event":"ping","ping":{"sent":100,"received":100,"interval_ms":1000}}
{"event":"disconnected"}
```

`status` emits `event=lease` with the current lease. `ping` is admitted once
per session; its only destination is the DHCP router. Any lost echo remains
visible in `received`. The helper uses the fixed interface, count and
interval; stdin cannot supply a destination, command, path or ping flags.
Lease timestamps use seconds on Linux's shared `CLOCK_BOOTTIME` clock,
including suspend time and independent of wall-clock adjustments.
The station answers reverse echoes through Linux's ICMP responder throughout
the lease session. A router-side ping can run concurrently with the station's
ping. The caller verifies its independently captured echo pairs.

DHCP acquisition is bounded to 30 seconds, then the session to 240 seconds.
Renewals preserve the acquired address without a configuration gap. NAK,
lease loss/expiry, address or router changes during ping, malformed options
and DHCP child exit fail the session and trigger cleanup. DNS and the host's
default route are untouched; only the station address and its connected
route are installed. Explicit disconnect, EOF, cancellation and `stop` also
release the DHCP child and deauthenticate the station. `managed` restores
the fixture's ordinary managed-interface/rfkill state, with the permanent
NetworkManager exclusion still in place.

The DHCP binary is BusyBox 1.38.0 with only its `udhcpc` applet. BusyBox is
built locally from verified source and run only on this
host; it is not committed, included in CI artifacts or redistributed.
Its source archive is verified by SHA-256, with the build configuration in provenance.
The [upstream-derived source hash](https://raw.githubusercontent.com/buildroot/buildroot/master/package/busybox/busybox.hash)
is pinned in `oer_lab_fixture::udhcpc`. Build it without root or RF:

```console
cargo stand fixture build-udhcpc
```

The source, configuration, binary and provenance live under
`target/hil/udhcpc`; no system DHCP package or NetworkManager takeover is
required. Schema 17 requires the station JSON profile and an exact capability
check before operating the fixture. Callers retain their station claim until
the foreground session exits and allow 20 seconds for its cancellation cleanup.
