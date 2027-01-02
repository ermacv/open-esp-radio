# Wi-Fi access point

`oer-protocols-ieee80211-core-roles-ap`: the access point's control plane as
one sans-IO machine, `machine::AccessPoint`. It decides who is a client, in
which state and with which keys, for an open network, or a personal one of WPA2,
of WPA3 or of both. The task of a program that has it is the [runtime](../../../runtime/README.md)'s; no image has one yet.

The machine is built once in its place, with a place for each of `CLIENTS`
clients and of `EXCHANGES` SAE exchanges at a time, and serves any number of
runs there. The composition lends it a room (`AccessPointRoom`), in which each client's place and
the tables of the exchanges and of the PMKs are made where they stay; the machine holds them. It carries no data, holds no port token and touches no clock. What
came is handed in (`receive`, `bss_ended`, `client_ended`, `query_ended`,
`computed`, `stranger`, the commands); then `poll_action` is carried out until it
answers `None`.

It speaks to the data engine (`oer-protocols-ieee80211-core-datapath`) by the
commands of its four lanes alone, each of which has one end, and asks it nothing
between them. The composition gives it the tickets of the lanes, four blocks of the
port, one a frame, and the places in which the BSS's facts, a client's link and its
key cross. They lie in one place for the program's life (`AccessPointPermits`), as large as the clients
make it, and what crosses is its handle: an access point has it from its making on, and gives it back
(`give`) once it is idle and every one of them is home.

- **What is out says what is on its way.** The tickets are the record: the machine
  keeps no second one, and a place is given to another client only when every ticket
  of the last one is home.
- **No order holds between two lanes**, so what needs a client's link goes once the
  link's making ended: its response, then its EAPOL.
- **The machine keeps no client's power state** and numbers no frame: the engine does. A PS-Poll
  is the engine's too, and so are the beacons, their schedule and the Probe Responses: the
  machine says what they announce with the start (`BssSays`), and what the members ask of every
  transmitter as it changes.
- **The group's packet number is asked before each Message 3**, first or repeated
  (`ClientWord::Reads`): the standard asks for the current one (IEEE Std 802.11-2024,
  12.7.2). It is asked while a block is here; when another frame took the block meanwhile,
  it is asked again.
- **A lost client is told so** (`stranger`): a Deauthentication to an address that has no place here, a Disassociation to one
  that is authenticated and no more (IEEE Std 802.11-2024, 11.3.3, 11.3.5.1). It goes in the clear, for the client's key is
  gone. One who protects its management frames asks by an SA Query, has no answer, and leaves by itself (11.13).
  What calls for it anybody can send from any address, so the answers are bounded: an address is told once in
  `AccessPointPolicy::stranger`, and no more than `STRANGERS` addresses in that time. A frame of a client that has its
  place is no stranger's.
- **A frame is encoded in the block that it goes from.** One that is not made ends as one that
  did not go.

| Module | Holds |
| --- | --- |
| `machine` | The inputs, the steps, the replies and the frames |
| `machine::courier` | The tickets, blocks and places that go with the commands |
| `machine::run` | The network's security, its run and the run's keys |
| `machine::admission` | The place of a newcomer, and the association a client may begin |
| `client` | One client: a sum by state, what moves it, and what it owes as a view of the state that owes it |
| `client::protection` | An authorized client's protected management frames and the SA Query of each side |
| `profile` | The network: its name, security, DTIM period and number of clients |
| `policy` | The application's numbers |
| `security_policy` | What a network offers in its RSN element and whom it admits |

## A client

Every input has one answer in every state; `machine/tests/table.rs` is that
table, run through the public calls.

| State | What exists in it |
| --- | --- |
| Free | nothing |
| Authenticated | the address, what it proved (nothing, or the password by SAE), its response, a deadline to associate |
| Associating | the request's facts, the start (open, or the handshake), and how far the former link's end (a frame that tells of it first, if its client answered no query), the new link and the response are |
| Handshaking | the handshake and where its present message stands; the pairwise key goes with the first Message 3, before it; from Message 2 on, the management frames of an association that protects them are protected |
| Authorized | the KCK, the KEK and the counter by which it is told of the group's next key, and how far that is; what the engine and the application were told, when its silence is asked after; the SA Query of a client that protects its management frames; the `Negotiator` of the agreements for what is sent to it, by a policy that has any |
| Leaving | the cause and what is left: the frames that tell it, and the link's end behind the last of them |
| Left | an associated client of which nothing is left but its notice |

- A poll settles every place first: `Place::settle` does what time and the
  finished steps do, and the same walk counts the members' protection. Then
  `Place::owes` gives a view of the one state that owes something. The view
  borrows the step it moves, and its `went` is the transition, so no state is
  matched a second time.
- What a run needs is in the network it serves (`Life`, `Security`): no
  function asks whether there is a network, a PMK or a run.
- The network says its country and its operating class on a channel of any width (`ApConfig::country`; IEEE Std
  802.11-2024, 11.15.3.1, 10.22.3): a Country element in its beacons and Probe Responses, and a Supported
  Operating Classes one there and in each association response. The country, its channels and its powers are
  those of the instance's channel list (`BssChannel::country`), a constant where the list is one, and the
  classes are global (Annex E, Table E-4). The class is that of the channel that the network is on, so
  it changes as the network moves.
- Its channel and its beacons' interval are said at its start (`AccessPoint::start`), and the run alone holds them; as
  the engine's word of a switch says that the new channel begins, it is the run's. The channel is one that the
  composition made with the access point's advertisement (`BssChannel`), so neither a start nor a switch refuses it.
- A network announces its move to another channel (`AccessPoint::switch`) and
  falls silent at it until the radio has moved with it. The installation's `Mover` moves the
  radio; without one a stop and a new start serve again.
- A silent client leaves behind `inactivity` and is not asked before, as the vendor does not: the time is the
  application's, and the engine says when the client was last heard (`ClientWord::Reads`).
- Every frame fits `AP_FRAME_CAPACITY` octets by the build, so its writer answers a
  length and nothing else.
- A Message 3 that is not built (the engine stopped, or there is no group key
  to carry) ends as a frame that did not go: its window opens, and the client
  leaves by its attempts.
- A place owes one thing at a time and has at most one frame on its way. It
  is given to another client only when it is free and nothing of it is on its way, so no late
  end meets another client and no generation is counted.
- A link is made held when the association is accepted, passes the
  handshake's EAPOL, and carries data from Message 4 on, on an open network from the
  delivery of the response on.
- No client holds a PMK: a step of its handshake is lent the network's, or, of
  one that joins by SAE, that of the client's last exchange, from the PMKSA cache. Which, its handshake's AKM says.
- A run's group keys are drawn at its start, and the engine has the BSS with the GTK before
  anybody is admitted. A start that the engine refuses is told (`ApNotice::NotStarted`), and the
  network is idle again.
- **The group's keys change while the network serves** (IEEE Std 802.11-2024, 12.7.7; `machine/renewal.rs`): behind a
  client that left, which knows them, and by time, both the application's (`GroupRenewal`). Each client whose port is open
  is told of the next GTK, and of the next IGTK if it protects its management frames, under its pairwise key. Once all have
  answered, or left, the engine changes the key (`BssCommand::GroupKey`); until then the group's frames go under the last
  one, which a client keeps beside the next, for their Key IDs differ. So nobody misses a frame.
  - There is one change at a time. Who leaves within `behind_a_leave` of the first is of the same one, and the first one's
    time does not move; who leaves during a change is behind another only if it was told the next key. So a client that comes
    and goes without end causes one change in each such time at the most.
  - Who does not answer is told again as often as of a message of the four-way handshake, and leaves with the reason 16
    (`ApLeaveCause::GroupKeyTimeout`). The engine keeps a message for a client that sleeps, its time the longest that a
    client may sleep and a frame's own; its window begins behind its end, and one that waited for all its time is
    an attempt that nobody answered: every beacon of a Listen Interval said that it is there.
    Two clients are told at once, which leaves two blocks for who joins.
  - A Message 3 names the key in use. A client that was told the last one is told the next once its port is open. While the
    engine changes the key no Message 3 goes, for it says a packet number of the key that it names.
  - Nobody's answer in the open counts, and what a client asks for (the Request bit) is passed over (12.7.7.1, NOTE 2).
- **A farewell waits for a client that sleeps** in the engine, for its Listen Interval and a frame's own time. If the first of
  two waited in vain the second is not said. A message of the group's key may wait before them, so the place of a client that
  is never heard again is free within twice that time, some 7 s with a sleep of 3 s. Until its farewell goes the client's
  data is taken. Those who are told of a key and those who are told of their end wait in two blocks together. Nobody tells
  who leaves the group's next key, and its change does not wait for the farewell. **A stop waits for nobody**: the engine is told
  first that the network closes (`BssCommand::Closes`), and every frame goes at once (`DEPARTURE:` at `AccessPoint::stop`).
- A client that leaves is told over its link, which ends behind the last frame; one that has none
  is told at its address.
- One reply to an address without a place is out at a time; what comes meanwhile is dropped, and
  its sender asks again.
- `stop` ends every client by its frames and leaves the interface empty; `finish`
  ends a run whose port stopped, erases its secrets in place and tells no client. Either ends with
  the engine's stop of the BSS, whose end brings the place of the BSS's facts back: the next run
  starts behind it. An operation of the curve engine on its way is waited for by
  neither: its answer says nothing to the next run. `give` waits for it, whose permits have the right to ask.

## A WPA3 network

**A client is admitted by SAE and removed only by itself or by the access
point.**

- SAE alone, with management frame protection required, both methods of the
  password element, CCMP and BIP-CMAC-128. The profile carries the password and
  its token for the network's name, derived once by the composition.
- The exchanges are `oer-protocols-ieee80211-core-security-rsn`'s
  (`sae::responder`). They compute on a curve engine outside the machine:
  `ApAction::Compute` is started with the right to ask (`AccessPointTypes::Curve`), and `computed` brings its
  completion and the right again.
- The RSNXE does not say SSID protection (bit 21, IEEE Std 802.11-2024, Table 9-373), and Message 3 does not name the
  network: the standard makes it a capability and asks nobody for it. It would save nobody here, for the name is in a
  pre-shared key and in an element made by hash to element, a client that is able to hash to element and comes by the loop
  is refused, and one from which the RSNXE was hidden finds it in Message 3.
- A station whose Confirm verified has a place, or is refused by its Confirm
  with status 17. Its PMK stays in the PMKSA cache of the run, ten of them.
  With more clients than that proving themselves at once, one whose PMK was
  dropped before its association is told 53 and proves itself again.
- Open System is answered: a client that names a PMKID of the cache resumes it.
  Without one its association is refused with status 53.

## A network of WPA2 and WPA3

`ApSecurity::Wpa2AndWpa3` is the transition mode of the Wi-Fi Alliance's WPA3 Specification 4.0, 2.3: PSK, PSK by
SHA-256 and SAE in one RSN element, of one password. A client joins by the one AKM that its request names; a request
that names several is refused. What is said above of SAE holds for one that joins by it.

| The client | asks for SAE | asks for the pre-shared key |
| --- | --- | --- |
| proved itself by SAE | by the PMK of that exchange | is refused with status 43, a rule of ours |
| came by Open System | by a PMKSA of the cache that it names, else refused with status 53 | joins |
| is authorized | is asked first whether it holds its association, where that protects its management frames | the same |

**How it shows both is the profile's** (`RsnOverriding`). `With` is the compatibility mode (2.4 and 15 there), for stations
that stumble over an RSN element with more than they know:

- The RSN element says PSK alone, without MFPC, and SAE stands in an RSNE Override element behind all others, with an
  RSNXE Override that says hash to element. There is no RSNXE, in the association response neither.
- A request is measured by the element that it names (RSN Selection), and Message 2 has to name the same. One that names
  none asks for a pre-shared key, or for SAE, of which it knows from elsewhere. It has not heard of hash to element,
  so its hunting and pecking is taken.
- A client by the pre-shared key has no protected management frames there, whatever it is able to: the element that it
  took says none.
- Message 3 has the overriding elements for a client whose SNonce says that it reads them, and for no other.

The profile of a network that has SAE says too whether the transition to it is over (`PersonalTransition`, section 9
there): `Over` goes in Message 3 to who came by SAE, whose stations then join no access point of this name by a
pre-shared key. Whether each of them has WPA3 the application knows alone, so nothing here says it by itself.

`ApNotice::Joined` says by which AKM a client joined and whether its management frames are protected.

## Protected management frames

Whether an association protects them is the client's fact, held from its start: the access point is able to where
the element that the client took says so, and then the client's own element decides (IEEE Std 802.11-2024, 12.6.3).

| Network | It says | A client that is able to | One that is not |
| --- | --- | --- | --- |
| WPA2 | MFPC, BIP-CMAC-128 | protects them | joins without |
| WPA2 and WPA3 | MFPC, BIP-CMAC-128 | protects them | joins without by the pre-shared key; by SAE is refused |
| WPA2 and WPA3, overriding | none in the RSN element; MFPC and MFPR, BIP-CMAC-128 beside it | protects them by SAE; joins without by the pre-shared key | the same; by SAE is refused |
| WPA3 | MFPC and MFPR, BIP-CMAC-128 | protects them | is refused |

- Such a client's Deauthentication, Disassociation and SA Query are protected under its
  pairwise key from Message 2 on: the port opens them, and the data engine counts their packet
  numbers. An open one changes nothing from then on, nor
  does a replay.
- What tells such a client that it leaves goes under its key, once the engine has it.
- An association request comes open and in anybody's name. An authorized
  client is asked first by an SA Query, and the request is told status 30 and
  when to come back. An answer keeps the client, and so does any frame that
  its key verified since the query began: the engine is asked when
  the query's time is up (`ClientWord::Reads`), and again when a request comes later behind
  that word than a query runs (`sa_query.timeout`), which is told to come back at once. Without either the next request
  within `association` goes through; the client is told by a Disassociation under
  its old key before that link ends.
- The first Request goes at once: who sent an association request listens for
  its answer. Those after it are questions of the engine's, which keeps one for a client
  that sleeps, no longer than the query runs. A query of which the client
  acknowledged no Request says nothing of it and ends as if none had run: a
  client that dozes hears none, and that it dozes or listens is one bit that
  anybody can send. What remains, as in the standard's procedure, is somebody
  who acknowledges in the client's place.
- The access point sends no group-addressed management frame: the IGTK, which
  each such client gets in its Message 3, protects none yet.

## HE

An access point whose advertisement has HE (`Advertisement::he`) runs each network that begins 20 MHz wide with it: the start draws a
color of 1 to 63 (IEEE Std 802.11-2024, 26.17.3.2), which the network keeps for its life, and the Beacon, the Probe Response and the
(Re)Association Response to a client served by HE say HE Capabilities and HE Operation (`HeNetwork`). A network that begins at 40 MHz
has HT alone. One that moves to a wider channel keeps its HE, and its HE clients are sent 20 MHz.

A client is served by HE (`ClientFormat::He`) where its request says HT and HE-MCS 0 to 7 of one stream both ways (26.17.1, 27.1.1); else by
what is left of it. What an access point of ours does not do of HE, and why, is said at the function that makes the elements
(`he`, `soc/espressif/family/radio/ieee80211/policy/src/access_point.rs`).

## Agreements for what is sent

An authorized client with QoS and HT has a `Negotiator` of `core/upper-mac`, the same that a station has for its
access point. The machine carries its words, in this order:

| Step | By | Waits for |
| --- | --- | --- |
| what a TID has, at every end of a negotiation and of an agreement | `ClientWord::Agreement` | the end of the client's last word |
| a DELBA, or a request | a question of the engine's | that word's end, the end of the last question, and of an SA Query that runs: whether the client is there is asked first |
| which TIDs are watched | `ApAction::Watch` | the end of the last watch |

- No order holds between the lanes, so a question and a watch go behind the end of the word before them, and the next
  link of a client is made behind the end of the last one's watch.
- The client's ADDBA Response and its DELBA as the recipient are taken as its association has them: of a client whose
  management frames are protected what its key opened, and an open one of any other. The open one can be anybody's: a
  Response needs the Dialog Token of the request that is out, and a DELBA costs one agreement, which the next data asks
  for again.
- A client that is asleep is asked nothing: a request that finds it so ends by `frame`, costs no attempt, and is made
  again as the client is awake and data comes.
- The agreements end with the association, the link and the network, and nobody is told: the client's end with them.

## Departures from the vendor

Each is signed at its site with the vendor's `SOURCE:`
(`git grep -n "DEPARTURE:"`).

- A refused request to associate or to reassociate changes nothing of its client. The standard ends the
  link of a client without management frame protection whose reassociation is refused (IEEE Std 802.11-2024,
  11.3.5.5), and anybody can send that request.
- An SAE exchange whose Confirm did not verify is kept for its station and counts no longer among the open
  ones, by which newcomers are asked for a token. The standard ends it (12.4.8.6.5), and anybody can send
  that Confirm.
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
- A station that authenticated and did not associate is told by a Disassociation
  that its data is not taken, and stays authenticated (IEEE Std 802.11-2024,
  11.3.5.1); the vendor sends a Deauthentication.
- The network has one password, without an identifier: a Commit that names one is refused with status 123 before
  anything is computed (IEEE Std 802.11-2024, 12.4.5.4), and no beacon says that identifiers are in use.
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
| `sa_query` | 200 ms, 1 024 ms; its limit of ten Requests is never reached | `libnet80211.a[ieee80211_hostap.o]::ap_try_sa_query_process` |
| `answer` | none; how long a Probe Response waits for the air | |
| `group_window` | 4 frames: half of the air at 1 Mbit/s with a DTIM in each beacon; the figures stand at `GroupWindow` | |
| `frame` | none; how long a frame without a deadline of its own waits for the air | |
| `sleep` | not looked for; how long a client may sleep, `inactivity` at the most. One that asks for longer is refused with status 51 | |
| `agreements` | not read; how the access point negotiates agreements for what it sends (`TxBlockAckPolicy`), or that it negotiates none | |
| `group_renewal` | not read here; 500 ms behind a leave, as `hostapd` 2.12 has it with `wpa_strict_rekey`, and 86 400 s | |
| `inactivity` | 300 s | `hostap_handle_timer_process` +0xd8..0x13c |

**There are two sets of contention.** What the clients go by is what the beacon tells them (`Advertisement::wmm`), and the
composition gives it. What the access point's own frames go by is `ApConfig::edca`, which the program gives.

## Limits

- **Two of its clients cannot reach each other.** What a client sends goes to the access point's own network, a
  frame to a group too, and none of it goes back into the air (`Interface::AccessPoint` of the
  [bridge](../../../../bridges/ieee80211-ethernet/README.md)).
- The access point does not listen around itself. A 40 MHz network in 2.4 GHz neither looks for overlapping ones
  before it starts nor narrows for its neighbours (IEEE Std 802.11-2024, 11.15.3.2 and 11.15.12), and networks without
  HT nearby are not observed: the protection that beacons and association
  responses announce is the members' (`AccessPoint::bss_protection`).
