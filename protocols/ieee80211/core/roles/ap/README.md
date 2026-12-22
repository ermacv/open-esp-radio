# Wi-Fi access point

`oer-protocols-ieee80211-core-roles-ap`: the access point's control plane as
one sans-IO machine, `machine::AccessPoint`. It decides who is a client, in
which state and with which keys, for an Open or a WPA2-Personal network. No
other crate uses it yet.

The machine is built once in its place, with a place for each of `CLIENTS`
clients, and serves any number of runs there. It carries no data, holds no
port token and touches no clock. What came is handed in (`receive`,
`frame_ended`, `pairwise_key_ended`, `group_key_ended`, `power`, `stranger`,
the commands); then `poll_action` is carried out until it answers `None`.
What needs an answer at once is an `ApAsk`, resumed by its `answer`: for whom
an MSDU waits, the group key's last packet number, when a client was last
heard.

| Module | Holds |
| --- | --- |
| `machine` | The network and its run, the admission of clients, the replies and the frames |
| `client` | One client: a sum by state, what moves it, and what it owes as a view of the state that owes it |
| `profile` | The network: its name, security, channel, beacon and number of clients |
| `policy` | The application's numbers |
| `security_policy` | What a network offers in its RSN element and whom it admits |
| `beacon`, `tbtt` | The announced move to another channel as the beacons count it; the TSF's link to the owner's clock and the schedule of the target beacon transmission times |

## A client

Every input has one answer in every state; `machine/tests/table.rs` is that
table, run through the public calls.

| State | What exists in it |
| --- | --- |
| Free | nothing |
| Authenticated | the address, its response, a deadline to associate |
| Associating | the request's facts, the start (open, or the handshake), and how far the former link, its key and the response are |
| Handshaking | the handshake and where its present message stands; the pairwise key is written between Message 2 and Message 3 |
| Authorized | the key's place, what the link's holder and the application were told, when its silence is asked after |
| Leaving | the cause and what is left: the link's end, the frames that tell it, the key's removal |
| Left | an associated client of which nothing is left but its notice |

- A poll settles every place first: `Place::settle` does what time and the
  finished steps do, and the same walk counts the members' protection. Then
  `Place::owes` gives a view of the one state that owes something. The view
  borrows the step it moves, and its `went` is the transition, so no state is
  matched a second time.
- What a run needs is in the network it serves (`Life`, `Security`): no
  function asks whether there is a network, a PMK or a run.
- Every frame fits the machine's buffer by the build, so its writer answers a
  length and nothing else.
- A Message 3 that is not built (the engine stopped, or there is no group key
  to carry) ends as a frame that did not go: its window opens, and the client
  leaves by its attempts.
- A place owes one thing at a time and has at most one frame on its way. It
  is given to another client only when it is free and quiet, so no late end
  meets another client and no generation is counted.
- A link is made held when the association is accepted, passes the
  handshake's EAPOL, and carries data from Message 4 on.
- A client holds no copy of the network's PMK: its handshake says whose key a
  step needs, and the profile lends it.
- A run's group key is drawn at its start and installed before anybody is
  admitted. Message 3 carries the number the installed key handed out last,
  asked when the message is built.
- Frames before a link and after it are numbered by the machine, the others
  by the holder of the link's numbers (`ApFrameNumber`).
- One reply to an address without a place and one probe response are out at a
  time; what comes meanwhile is dropped, and its sender asks again.
- `stop` ends every client by its frames and takes the keys off; `finish`
  ends a run whose port stopped, erases its secrets in place and owes the
  port nothing.

## Departures from the vendor

Each is signed at its site with the vendor's `SOURCE:`
(`git grep -n "DEPARTURE:"`).

- An Authentication changes nothing of an associated client; its Association
  Request does. The vendor ends the association at the Authentication, which
  anybody can forge.
- A client that only authenticated gives its place to a newcomer when the
  network is full, the oldest first; the vendor refuses the newcomer. An
  associated client never gives way.

## The application's numbers

The core names none of them (`ApPolicyValues`). The vendor's:

| Value | Vendor | Source |
| --- | --- | --- |
| `association` | 15 s | `libnet80211.a[ieee80211_hostap.o]::hostap_handle_timer_process` +0x192..0x1b8 |
| `handshake_first` | 1 s; hostapd 100 ms | ESP-IDF `components/wpa_supplicant/src/ap/wpa_auth.c`, `wpa_send_eapol`; hostapd `src/ap/wpa_auth.c`, `eapol_key_timeout_first` |
| `handshake_later` | 1 s; hostapd the same | the same functions |
| `handshake_repeats` | 3 (four transmissions) | the same file of ESP-IDF, `dot11RSNAConfigPairwiseUpdateCount` |
| `inactivity` | 300 s | `hostap_handle_timer_process` +0xec..0x150 |

## Limits

- WPA3 is not offered: the network has no variant for it. A management frame
  that says it is protected is dropped.
- The group key is not renewed while a run lasts, a client that leaves
  included.
- The beacon's ERP and HT protection do not follow the members; an
  association response's do (`AccessPoint::bss_protection`). Overlapping
  legacy networks are not observed.
- The beacon can announce a channel switch (`beacon::ChannelMove`), and the
  machine has no command for it.
- Whether the access point's advertisement can be sent on a network's channel
  (`ApChannel`) is asked when the network is given: the advertisement is the
  image's and the channel the application's.
- The Listen Interval bounds nothing, and a silent client is not polled before
  it leaves, as the vendor does not.
- 40 MHz in 2.4 GHz is the profile's choice: the 20/40 coexistence rules are
  not checked here.
