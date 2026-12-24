# Wi-Fi access point

`oer-protocols-ieee80211-core-roles-ap`: the access point's control plane as
one sans-IO machine, `machine::AccessPoint`. It decides who is a client, in
which state and with which keys, for an Open, a WPA2-Personal or a
WPA3-Personal network. No other crate uses it yet.

The machine is built once in its place, with a place for each of `CLIENTS`
clients and of `EXCHANGES` SAE exchanges at a time, and serves any number of
runs there. It carries no data, holds no port token and touches no clock. What
came is handed in (`receive`, `frame_ended`, `pairwise_key_ended`,
`group_key_ended`, `computed`, `woke`, `polled`, `stranger`, the commands);
then `poll_action` is carried out until it answers `None`.
`woke`, `polled` and `stranger` are what the data engine hears of a client
(`oer-protocols-ieee80211-core-datapath`'s `ClientEvent`), in the same types;
`polled` answers who has the frame, the machine or the holder of the data,
or that the client named an identifier that is not its own.
What needs an answer at once is an `ApAsk`, resumed by its `answer`: which
clients sleep, for whom an MSDU waits and what of the group's has not gone, the
group key's last packet number,
when a client was last heard, whether the client sleeps that a frame of the
machine's goes to. The machine keeps no client's power state: the engine hears
it, holds the client's data by it, and is asked.

| Module | Holds |
| --- | --- |
| `machine` | The inputs, the steps, the replies and the frames |
| `machine::run` | The network's security, its run and the run's keys |
| `machine::admission` | The place of a newcomer, and the association a client may begin |
| `client` | One client: a sum by state, what moves it, and what it owes as a view of the state that owes it |
| `client::protection` | An authorized client's protected management frames and the SA Query of each side |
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
| Authenticated | the address, what it proved (nothing, or the password by SAE), its response, a deadline to associate |
| Associating | the request's facts, the start (open, or the handshake), and how far the former link (a frame that tells of its end first, if its client answered no query), its key and the response are |
| Handshaking | the handshake and where its present message stands; the pairwise key is written between Message 2 and Message 3; from Message 2 on, a WPA3 client's management frames are protected |
| Authorized | the key's place, what the link's holder and the application were told, when its silence is asked after; a WPA3 client's SA Query |
| Leaving | the cause and what is left: the frames that tell it, the link's end, the key's removal |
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
- No client holds a PMK: a step of its handshake is lent the network's, or on
  a WPA3 network that of the client's last SAE exchange, from the PMKSA cache.
- A run's group keys are drawn at its start, and the GTK is installed before
  anybody is admitted. Message 3 carries the number the installed key handed out last,
  asked when the message is built.
- Frames before a link and after it are numbered by the machine, the others
  by the holder of the link's numbers (`ApFrameNumber`).
- One reply to an address without a place and one probe response are out at a
  time; what comes meanwhile is dropped, and its sender asks again.
- `stop` ends every client by its frames and takes the keys off; `finish`
  ends a run whose port stopped, erases its secrets in place and owes the
  port nothing. An operation of the curve engine on its way is waited for by
  `stop`, as a frame is, and not by `finish`: it is not the port's.

## A WPA3 network

**A client is admitted by SAE and removed only by itself or by the access
point.**

- SAE alone, with management frame protection required, both methods of the
  password element, CCMP and BIP-CMAC-128. The profile carries the password and
  its token for the network's name, derived once by the composition.
- The exchanges are `oer-protocols-ieee80211-core-security-rsn`'s
  (`sae::responder`). They compute on a curve engine outside the machine:
  `ApAction::Compute` is started, and `computed` brings its completion.
- A station whose Confirm verified has a place, or is refused by its Confirm
  with status 17. Its PMK stays in the PMKSA cache of the run, ten of them.
  With more clients than that proving themselves at once, one whose PMK was
  dropped before its association is told 53 and proves itself again.
- Open System is answered: a client that names a PMKID of the cache resumes it.
  Without one its association is refused with status 53.
- A client's Deauthentication, Disassociation and SA Query are protected under its
  pairwise key from Message 2 on: the port opens them, and the data engine counts their packet
  numbers. An open one changes nothing from then on, nor
  does a replay.
- What tells such a client that it leaves goes under its key and is numbered by
  its link, so the link ends after the last of these frames.
- An association request comes open and in anybody's name. An authorized
  client is asked first by an SA Query, and the request is told status 30 and
  when to come back. An answer keeps the client, and so does a data frame that
  its key verified since the query began: the holder of its data is asked when
  the query's time is up (`ApAsk::LastHeard`). Without either the next request
  within `association` goes through, unless a management frame of the client is
  opened under its key meanwhile; the client is told by a Disassociation under
  its old key before that link ends.
- The first Request goes at once: who sent an association request listens for
  its answer. Those after it wait for a client that sleeps: its bit is set in the
  TIM, and `polled` or `woke` lets them go. A query of which the client
  acknowledged no Request says nothing of it and ends as if none had run: a
  client that dozes hears none, and that it dozes or listens is one bit that
  anybody can send. What remains, as in the standard's procedure, is somebody
  who acknowledges in the client's place.
- The access point sends no group-addressed management frame: the IGTK, which
  each client gets in its Message 3, protects none yet.

## Departures from the vendor

Each is signed at its site with the vendor's `SOURCE:`
(`git grep -n "DEPARTURE:"`).

- An Authentication changes nothing of an associated client; its Association
  Request does. The vendor ends the association at the Authentication, which
  anybody can forge.
- A client that only authenticated gives its place to a newcomer when the
  network is full, the oldest first; the vendor refuses the newcomer. An
  associated client never gives way, and one that proved itself by SAE gives
  way only to another one by SAE.
- An SA Query without an answer ends no association; the vendor disassociates
  the client. One that reached nobody is none: a departure from the standard's
  letter too, which counts the time from the beginning.
- A client that announces hash to element and proved itself by hunting and
  pecking is refused with status 1; the vendor's open part has no such check.

## The application's numbers

The core names none of them (`ApPolicyValues`). The vendor's:

| Value | Vendor | Source |
| --- | --- | --- |
| `association` | 15 s | `libnet80211.a[ieee80211_hostap.o]::hostap_handle_timer_process` +0x196..0x1bc |
| `handshake_first` | 1 s; hostapd 100 ms | ESP-IDF `components/wpa_supplicant/src/ap/wpa_auth.c`, `wpa_send_eapol`; hostapd `src/ap/wpa_auth.c`, `eapol_key_timeout_first` |
| `handshake_later` | 1 s; hostapd the same | the same functions |
| `handshake_repeats` | 3 (four transmissions) | the same file of ESP-IDF, `dot11RSNAConfigPairwiseUpdateCount` |
| `sae` | tokens from 2 open exchanges on, an exchange kept 15 s, a token's key 60 s | ESP-IDF `components/wpa_supplicant/src/ap/ap_config.h`, `SAE_ANTI_CLOGGING_THRESHOLD`; the node's 15 s above; `src/ap/comeback_token.c` |
| `sa_query` | 200 ms, 1 024 ms, 10 Requests | `libnet80211.a[ieee80211_hostap.o]::ap_try_sa_query_process` |
| `inactivity` | 300 s | `hostap_handle_timer_process` +0xd8..0x13c |

## Limits

- What the client's key verified is asked once, at the end of the query. Data of
  the client that comes after it, and before the request that comes back, does
  not close what the query opened; `association` bounds that time.
- WPA2 clients' management frames are not protected: a management frame of
  theirs that says it is protected is dropped.
- The group keys are not renewed while a run lasts, a client that leaves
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
