# Linux fixture hostapd

`cargo stand fixture build-hostapd` downloads, verifies by SHA-256, patches, configures, compiles and tries the parser of
[hostapd 2.12](https://w1.fi/releases/hostapd-2.12.tar.gz), without root (`oer_lab_fixture::hostapd`). The archive and
the work lie in the checkout's `target/hil/hostapd`. The program and its `provenance.json`, the hashes of what it was made
of, stand beside the runs of the LAB service, in `$XDG_DATA_HOME/open-esp-radio/hostapd`: the service starts it without a
checkout.

**Nobody has to think of it.** A client that wants the laptop's radio runs the command before it asks for the lease
(`oer_lab_client::client::prepare`). Of the same inputs it does nothing; a new program takes the place of the old one by
a rename. The compiler and the system's libraries are inputs too.

`build.config` has nl80211, HT, VHT and HE, WPA2, SAE and the control socket. The patches, in their order:

| Patch | Whose | What |
| --- | --- | --- |
| `300-noscan.patch` | OpenWrt's, unmodified; its author and origin stand in its header | `noscan=1` takes away the scan for neighbours before 40 MHz **and** the reading of the stations' 20/40 reports; `ht_coex=0` the reports alone |
| `310-ht40-unscanned.patch` | ours | `oer_ht40_unscanned=1` takes away the scan alone: the network begins at 40 MHz, a report narrows it, and five intervals without one widen it again |

Ours is for one run, whose narrowing would have nothing left to narrow beside the neighbours of a house
(`LaptopCoexistence::HeededUnscanned`); no other profile writes its word. No patch bypasses the kernel's channel checks.
