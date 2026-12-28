# What the laptop's radio needs of its host

The Wi-Fi radio of the stand's host is the LAB service's ([`oer-lab-laptop`](../laptop/README.md)). Nothing of it runs as
root: the service starts each of its scripts by the launcher, a copy of `setpriv` that raises `CAP_NET_ADMIN`,
`CAP_NET_RAW` and `CAP_NET_BIND_SERVICE` as ambient capabilities for the script and the programs that it starts (`iw`,
`ip`, `rfkill`, `tcpdump`, `hostapd`, `dnsmasq`, `wpa_supplicant`, `udhcpc`). The capabilities reach every interface and
every port below 1024 of the host. Its files lie in `$XDG_RUNTIME_DIR/open-esp-radio/linux-net/`
(`oer_lab_fixture::linux_net`).

This directory holds the setup's udev rules and the inputs of the two programs that we build:
[`hostapd`](hostapd/README.md), and `udhcpc`, below.

## One-time setup

As the operator:

```console
install -D -m 0700 /usr/bin/setpriv ~/.local/libexec/oer-net-caps
```

Then once as root:

```console
sudo setcap cap_net_admin,cap_net_raw,cap_net_bind_service+p ~/.local/libexec/oer-net-caps
sudo install -m 0644 lab/linux-net/udev/53-oer-linux-net.rules /etc/udev/rules.d/
sudo udevadm control --reload && sudo udevadm trigger --subsystem-match=misc --subsystem-match=usb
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
- `enable-linger` keeps `$XDG_RUNTIME_DIR` from boot, without a login.

`cargo stand doctor` checks each of them by the right it gives, not by
the file: `/dev/rfkill` and every attached board's USB node open to the
user for reading and writing (access(2); another rule may grant them), the
launcher's capabilities and the linger. A stand file that
declares the host's station (`[local_station]`) needs them, and a
missing part fails naming its command; any other stand gets a note that
scenarios with the host's own adapter are not available. NetworkManager
leaves `wlan0` to the service through the stand's permanent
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

## `udhcpc`

`cargo stand fixture build-udhcpc` builds BusyBox 1.38.0 with its `udhcpc` applet alone, of `udhcpc.config` and a source
archive held to its SHA-256 (`oer_lab_fixture::udhcpc`; the
[hash](https://raw.githubusercontent.com/buildroot/buildroot/master/package/busybox/busybox.hash) is Buildroot's). It
stands beside the runs of the LAB service, in `$XDG_DATA_HOME/open-esp-radio/udhcpc`, as `hostapd` does, and a client that
wants the laptop's radio has both built before it asks for the lease. It runs on this host alone: it is not committed, in
no artifact of the CI and not redistributed.
