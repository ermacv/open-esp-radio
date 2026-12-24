# Linux fixture contract

`oer-lab-fixture` is the library of the Linux fixture software of the HIL
stand: where the `linux-net` helper and its state are (`linux_net`), the
typed station profiles and the DHCP and ping reports of the station client
(`network_client`), the requests and reports of the finite helper
`open-radio-probe` (`probe`), and the pinned builds of the fixture's
`hostapd` and `udhcpc` (`cargo stand fixture build-hostapd|build-udhcpc`).

The helper programs are packages without a library, so the contract has one
definition: `lab/fixture-helpers` holds `open-radio-net-client` and
`open-radio-probe`. They and the helper script
(`lab/linux-net/open-radio-net`) run from the checkout under the
operator, with the capabilities the launcher raises
([one-time setup](../linux-net/README.md#one-time-setup)); nothing installs
them and nothing runs as root. The library's repository dependencies are
`oer-os-files`, `oer-os-process`, `oer-portable-time-values` and
`oer-protocols-ieee80211-wire`.

The helper keeps its state, its daemons' control sockets, pid files and
leases in `$XDG_RUNTIME_DIR/open-esp-radio/linux-net/`, a directory of the
operator alone. `linux_net` names the same places as the script, and its
tests hold the two to the same words.

The pinned `hostapd` and `udhcpc` builds download an archive again when it
is absent or fails its digest.
