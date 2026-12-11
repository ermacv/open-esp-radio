# HIL scenarios

A HIL scenario tests the devices under test from the host. The HIL core
(`protocols/hil`, `tools/hil/link`) only carries data and commands; the
harness (`tools/hil/harness`) holds a scenario's run: it leases the board
and runs the cases. Everything a scenario knows lives here or beside the
product contract it uses.

A probe differs from a scenario only in what it is allowed to use. A probe may use an API of any level, `unsafe` and any other means it needs; a scenario uses only the public API. The work between the DUT and the host is done through the HIL protocol and the agent.

| Directory | Contents |
| --- | --- |
| `images/` | RPC images on the `oer` application entry: the HIL agent and the handlers of the services the image mounts. Several scenarios share one image. An image builds the same `boot` as the example of its function and differs only by features, explicit settings and its handlers. |
| `probes/` | Images below the entry. A probe whose manifest declares `console = "hil"` serves its services through the same agent; the others still print console lines ending in `OER-RESULT:`. |
| `services/` | Test-only service vocabularies: requests, responses and, where it is generic, the handler over a product contract. A product contract's vocabulary lives beside the contract. |
| [`agent`](agent/README.md) | The HIL agent: what a probe or an image on the `oer` entry serves besides its handlers, below the entry. |
| `scenarios/<scenario>/` | One host program per scenario: its cases, its independent reference and its verdict, over `oer-tools-hil-harness`. |

| Image | Services |
| --- | --- |
| [`hil-aes`](images/aes/README.md) | AES |
| [`hil-wifi-access-point`](images/wifi-access-point/README.md) (outside the build) | Wi-Fi access point: serve, status and stop over the `oer` access point |
| [`hil-wifi-station`](images/wifi-station/README.md) (outside the build) | SDK station: connect, address, link loss and status over the `oer` station and its network core, which has no TCP: an exchange is refused; Wi-Fi station: join, status and leave over the same station; fault: an exception raised on request; load: UDP load on the station's address and the library's observations of its work |

The images and scenarios marked "outside the build" stand on the old Wi-Fi
path and stay as sources ([repository layout](../docs/repository-layout.md)),
and so do the scenarios and services that serve only them (`sdk-station`,
`wifi-access-point`, `fault`).

| Scenario | Image | Checks |
| --- | --- | --- |
| [`aes`](scenarios/aes/README.md) | [`hil-aes`](images/aes/README.md) | The product hardware RFC 3394 key unwrap against the RFC's known answer and an independent host wrap |
| [`radio-pair`](scenarios/radio-pair/README.md) | the probes [`esp32s31-rx-ring`](probes/esp32s31-rx-ring/README.md) (receiver) and [`esp32s31-case-c-sender`](probes/esp32s31-case-c-sender/README.md) (sender) | The receive ring's cases R1 to R4 over case C's frames, each boot's snapshots and receive counters kept for `radio-pair-compare` |
| [`sdk-station`](scenarios/sdk-station/README.md) (outside the build) | [`hil-wifi-station`](images/wifi-station/README.md) | The `oer` station on the lab router's WPA2 network: a wrong passphrase is a handled failure without a reset, it joins, takes a DHCP address, exchanges a line over TCP with the host, rejoins after a deauthentication, and its address wait times out while the router serves no DHCP; an exception raised on request is recorded, reset and served once by the next boot |
| [`timer-facts`](scenarios/timer-facts/README.md) | the probe [`esp32s31-timer-facts`](probes/esp32s31-timer-facts/README.md) | Whether a SYSTIMER comparator of the ESP32-S31 whose enable and interrupt enable were written once at boot takes a new target; every answer is a measure of the results file |
| [`wifi-access-point`](scenarios/wifi-access-point/README.md) (outside the build) | [`hil-wifi-access-point`](images/wifi-access-point/README.md) | The `oer` Wi-Fi access point against the stand's Linux station: it serves a WPA2 BSS and beacons, the station associates and pings it, and it stops |
| [`wifi-load`](scenarios/wifi-load/README.md) (outside the build) | [`hil-wifi-station`](images/wifi-station/README.md) | UDP load between the host and the station through the lab router, RX, TX and both, up to 100 Mbit/s offered: throughput, loss, reordering, RTT and CPU, reported only |
| [`wifi-station`](scenarios/wifi-station/README.md) (outside the build) | [`hil-wifi-station`](images/wifi-station/README.md) | The `oer` Wi-Fi station joins the lab router's WPA2 network, takes a DHCP address, answers the router's pings and leaves, each checked on the router |

A scenario of several devices names each by its role
(`Scenario::with_roles`, `Role`); its program runs with `--board
<role>=<board>` for each, and a case reaches each through `Cx::device`.
`Cx`'s own requests and resets serve a scenario of one device; in
a scenario of several they leave the case incomplete. A case that works with one
device while another runs a long request posts it (`DeviceCx::post`) and
takes its answer later (`DeviceCx::wait`); until then that device takes no
other request.

Equipment a scenario needs besides its boards belongs to the stand
(`tools/lab`). The harness leases a scenario's boards and, for one whose
cases turn a radio on, the air (`Scenario::using_air`,
`Scenario::using_air_exclusively`); it reaches no other equipment.

A case records measurements through `Cx::measure`: each is printed. Every
run that opened its session writes
`target/hil/results/<scenario>-<time in ns>.json` after the lease is
released. The file opens with the source its images were built from: `tree`
(`git rev-parse HEAD^{tree}` of the checkout) and `dirty` (the paths `git
status --porcelain` names, empty for a clean checkout), both read before the
build. Then come its outcomes and measurements, the cleanup and the verdict.
A dirty run is not refused; its file says so.
