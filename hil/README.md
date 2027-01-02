# HIL scenarios

A HIL scenario tests the devices under test from the host. The HIL core
(`protocols/hil` over the [host link](../protocols/host-link/wire/README.md),
`board/host-link`) only carries data and commands; the
harness (`hil/host/harness`) holds a scenario's run: it holds the board
and runs the cases. A scenario of one board takes `--board any` too, the first that comes free. One that needs neither the air nor equipment runs on anybody's board, with no
laboratory (`cargo hil run aes`); one that needs more says so before it builds. Everything a scenario knows lives here or beside the
product contract it uses.

A probe differs from a scenario only in what it is allowed to use. A probe may use an API of any level, `unsafe` and any other means it needs; a scenario uses only the public API. The work between the DUT and the host is done through the host link and the agent.

**Two builds are compared by turns**: A, B, A, B, A, never one after the other, on one board, which
is the one whose power is cut before a cold start. Beside each figure of the air stands the foreign
traffic that the run heard. Where the figure is of cycles, each side has two or three seeds of the
layout, since the placement of the code alone moves it.

| Directory | Contents |
| --- | --- |
| `images/` | Images on `oer`: the HIL agent and the handlers of the services the image mounts. Several scenarios share one image. |
| `probes/` | Images on the composition itself. A probe whose manifest declares `console = "hil"` serves its services through the same agent; the others still print console lines ending in `OER-RESULT:`. |
| `services/` | Test-only service vocabularies: requests, responses and, where it is generic, the handler over a product contract. A product contract's vocabulary lives beside the contract. |
| [`echo`](echo/README.md) | What the images with a network have in common: its making, the echoes, and behind a radio the measurements of the link. |
| [`plan`](plan/README.md) | The numbers of that network: read by `echo` and by `cargo passes`. |
| [`agent`](agent/README.md) | The HIL agent: what a probe or an image on `oer` serves besides its handlers. |
| [`host/air`](host/air/README.md) | The judge of a monitor capture: what it heard of each transmitter, and what it did not hear. `host/air-count` is its program for a file by hand. |
| `host/echo` | The host's end of `echo`: datagrams and streams there and back, the measurements of a radio's link, and what a hart did for a frame. |
| `scenarios/<scenario>/` | One host program per scenario: its cases, its independent reference and its verdict, over `oer-hil-host-harness`. |

| Image | Services |
| --- | --- |
| [`hil-access-point`](images/access-point/README.md) | access point, link |
| [`hil-access-point-two-harts`](images/access-point-two-harts/README.md) | access point, link |
| [`hil-aes`](images/aes/README.md) | AES |
| [`hil-network`](images/network/README.md) | Ethernet |
| [`hil-network-two-harts`](images/network-two-harts/README.md) | Ethernet |
| [`hil-station`](images/station/README.md) | station, link |
| [`hil-station-and-access-point`](images/station-and-access-point/README.md) | station, access point, link |
| [`hil-station-he`](images/station-he/README.md) | station, link |
| [`hil-station-small`](images/station-small/README.md) | station, link |
| [`hil-station-two-harts`](images/station-two-harts/README.md) | station, link |

The images, scenarios and services of the old Wi-Fi path are at the tag
`legacy-unbuilt-2026-12-08` ([repository layout](../docs/repository-layout.md)).

| Scenario | Image | Checks |
| --- | --- | --- |
| [`access-point`](scenarios/access-point/README.md) | [`hil-access-point`](images/access-point/README.md) | An access point of ours serves the stand's router, by WPA2 and by WPA3: a lease, echoes and datagrams over the air, a network that ends with its client on it and comes again |
| [`access-point-crowd`](scenarios/access-point-crowd/README.md) | [`hil-access-point`](images/access-point/README.md) | Fifteen clients at once on our access point, a sixteenth that is refused, streams to all and from all, and one that leaves its place to another |
| [`access-point-crowd-two-harts`](scenarios/access-point-crowd-two-harts/README.md) | [`hil-access-point-two-harts`](images/access-point-two-harts/README.md) | The same cases with the network on hart 1, and the radio and the console on hart 0 |
| [`access-point-loads`](scenarios/access-point-loads/README.md) | [`hil-access-point`](images/access-point/README.md) | How two clients share the air of our access point, what a second one costs, how late its beacons go, and ten stops amid its clients; told, not judged |
| [`access-point-own-stations`](scenarios/access-point-own-stations/README.md) | [`hil-access-point-two-harts`](images/access-point-two-harts/README.md), and [`hil-station-he`](images/station-he/README.md) and [`hil-station`](images/station/README.md) on two boards | Stations of ours on an access point of ours: one by HE both ways, and one of HT alone beside it |
| [`access-point-phone`](scenarios/access-point-phone/README.md) | [`hil-access-point`](images/access-point/README.md), beside a phone | A phone on our network: its joins by each way, its sleep, a full stream to it asleep, a network that ends under it; run by hand |
| [`access-point-probed`](scenarios/access-point-probed/README.md) | [`hil-access-point`](images/access-point/README.md), and the port's probe on another board | What fifty Probe Requests a second for its name, and a flood of Data from addresses that nobody has, cost an access point of ours that serves a client |
| [`access-point-two-harts`](scenarios/access-point-two-harts/README.md) | [`hil-access-point-two-harts`](images/access-point-two-harts/README.md) | The same cases with the network on hart 1, and the radio and the console on hart 0, over HE, and what goes by it on the air |
| [`aes`](scenarios/aes/README.md) | [`hil-aes`](images/aes/README.md) | The product hardware RFC 3394 key unwrap against the RFC's known answer and an independent host wrap |
| [`network`](scenarios/network/README.md) | [`hil-network`](images/network/README.md) | A network without a radio: a lease from the host, datagrams, pings and a stream there and back over Ethernet frames carried by the console, and what the network counted |
| [`network-two-harts`](scenarios/network-two-harts/README.md) | [`hil-network-two-harts`](images/network-two-harts/README.md) | The same cases with the network on hart 1 and the console on hart 0 |
| [`station`](scenarios/station/README.md) | [`hil-station`](images/station/README.md) | A Wi-Fi station joins the stand's router by WPA2 and by WPA3, refuses a wrong password, leases an address, echoes, ends and starts again, and keeps its link while the keys of the group and of the beacons are renewed |
| [`station-and-access-point`](scenarios/station-and-access-point/README.md) | [`hil-station-and-access-point`](images/station-and-access-point/README.md) | One board joins the stand's router and serves the laptop at once: in either order, each role alone and beside the other, both under load, and while the router leaves, moves and is sought |
| [`station-beside-others`](scenarios/station-beside-others/README.md) | [`hil-station-two-harts`](images/station-two-harts/README.md), and the probe [`esp32s31-port`](probes/esp32s31-port/README.md) on two boards | What the station carries on a channel that two others hold, told alone |
| [`station-he`](scenarios/station-he/README.md) | [`hil-station-he`](images/station-he/README.md) | Which networks of HE a station with HE joins with it, by what they demand, what its request says, and that data goes both ways at HE rates |
| [`station-he-by-turns`](scenarios/station-he-by-turns/README.md) | [`hil-station-he`](images/station-he/README.md) and, as its guest, the vendor's receiver | What our station with HE and the vendor's receive on one board by turns; told, not judged, and run by hand |
| [`station-he-phone`](scenarios/station-he-phone/README.md) | [`hil-station-he`](images/station-he/README.md), beside a phone | What the router sends a station with HE and a phone at once, by its own count; told, not judged, and run by hand with the phone unlocked |
| [`station-he-two`](scenarios/station-he-two/README.md) | [`hil-station-he`](images/station-he/README.md), twice | What the router sends two stations with HE at once, by its own count, and what each receives; told, not judged, and run by hand |
| [`station-he-two-vendors`](scenarios/station-he-two-vendors/README.md) | the vendor's receiver, twice, as the guest of [`hil-station-he`](images/station-he/README.md) | What the router sends two stations of the vendor's with HE at once, by its own count; told, not judged, and run by hand |
| [`station-names-two`](scenarios/station-names-two/README.md) | [`hil-station`](images/station/README.md) with `names`, twice | Two devices of one name in a local network part it, and find each other |
| [`station-he-held`](scenarios/station-he-held/README.md) | [`hil-station-he`](images/station-he/README.md) | What a station with HE receives where the router is held to one rate or to less power; told, not judged, and run by hand |
| [`station-small`](scenarios/station-small/README.md) | [`hil-station-small`](images/station-small/README.md) | The same cases with the least memory of the radio |
| [`station-gate`](scenarios/station-gate/README.md) | [`hil-station-two-harts`](images/station-two-harts/README.md) | The gate of speed: UDP and TCP each way, their cycles, the echoes and the joins, each held to its figure |
| [`station-gate-he`](scenarios/station-gate-he/README.md) | [`hil-station-he`](images/station-he/README.md) | The same gate for HE at 20 MHz: UDP each way and the lone echoes |
| [`station-gate-vendors`](scenarios/station-gate-vendors/README.md), [`-32`](scenarios/station-gate-vendors-32/README.md) | the vendor's [program of speed](../lab/peers/esp32s31-wifi-speed/README.md) in the place of [`hil-station-two-harts`](images/station-two-harts/README.md) | What the vendor's station carries over the rows of the gate, with the settings of its own example and with our windows; told |
| [`station-two-harts`](scenarios/station-two-harts/README.md) | [`hil-station-two-harts`](images/station-two-harts/README.md) | The same cases with the network on hart 1, and the radio and the console on hart 0 |
| [`station-fails`](scenarios/station-fails/README.md) | the probe [`esp32s31-station-fails`](probes/esp32s31-station-fails/README.md) | A station whose radio is made to fail: it says why, and the station comes back by itself; behind the fifth failure in a row it stays off until it is asked |
| [`ecc-facts`](scenarios/ecc-facts/README.md) | the probe [`esp32s31-ecc-facts`](probes/esp32s31-ecc-facts/README.md) | The ECC accelerator's times and answers against the host's own curve, its borders, a calculation cut in the middle, its interrupt, and AES beside it; every answer is a measure of the results file |
| [`profile-shares`](scenarios/profile-shares/README.md) | the probe [`esp32s31-profile-shares`](probes/esp32s31-profile-shares/README.md) | Whether a profile by the sampler says the known shares of two functions |
| [`wifi-port`](scenarios/wifi-port/README.md) | the probe [`esp32s31-port`](probes/esp32s31-port/README.md), on three boards | The ESP32-S31's Wi-Fi port under the data engine: an access point and two stations, frames each way, open and sealed, each chain's end counted as its interrupt saw it, keys renewed under traffic, a second start, and one installation behind another |
| [`timer-facts`](scenarios/timer-facts/README.md) | the probe [`esp32s31-timer-facts`](probes/esp32s31-timer-facts/README.md) | Whether a SYSTIMER comparator of the ESP32-S31 whose enable and interrupt enable were written once at boot takes a new target; every answer is a measure of the results file |

A scenario of several devices names each by its role
(`Scenario::with_roles`, `Role`); its program runs with `--board
<role>=<board>` for each, and a case reaches each through `Cx::device`.
`Cx`'s own requests and resets serve a scenario of one device; in
a scenario of several they are its mistake. A case that works with one
device while another runs a long request posts it (`DeviceCx::post`) and
takes its answer later (`DeviceCx::wait`); until then that device takes no
other request.

Equipment a scenario needs besides its boards belongs to the stand
(`lab`). The harness leases a scenario's boards and, for one whose
cases turn a radio on, the air (`Scenario::using_air`,
`Scenario::using_air_exclusively`). What else a group's cases need, the
group names (`Group::leasing`): a run that holds one of them leases it, and
a run of other cases does not. A case reaches it by an operation of the LAB
service that runs beside its devices (`Cx::operate`), whose octets go to a
file beside the run's results. The harness itself knows no equipment.

A case records measurements through `Cx::measure`: each is printed. Every
run that opened its session writes
`target/hil/runs/<scenario>-<time in ns>/results.json` after the lease is
released. The file opens with the source its images were built from: `tree`
(`git rev-parse HEAD^{tree}` of the checkout) and `dirty` (the paths `git
status --porcelain` names, empty for a clean checkout), both read before the
build. An image that breaks a check of the linked image is refused before a board is leased; a
command with `--diagnostic`, for probes alone, runs it, and the run's last line and the file
(`diagnostic`, `broken_checks`) name the flag and each check that was broken. Then come its outcomes and measurements, what ended the run early, the cleanup and the verdict
([the words](host/harness/README.md#verdicts)).
A dirty run is not refused; its file says so.
