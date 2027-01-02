# Portable Wi-Fi station policy

This crate contains the station, independent of a chip, executor and network
stack. It is sans-IO: `machine` is one state machine for the whole lifecycle
(scan, SAE or Open System join, RSN four-way handshake, connected, background scan, group
rekey, leave) that takes the port's events, the channel arbiter's
notices, commands and time as values and leaves the port's
actions as values. The arbiter is lent to its step, `poll_action`, which is the one place where it
asks for a channel. A thin service loop over the lower-MAC port feeds it.

Produced actions and transmissions are `must_use`: the consumer performs or
forwards them before waiting again. The station holds nothing the port has a
limited number of. Its inputs carry outcomes and its actions carry values; it
is generic over the types of those values (`StaTypes`: the arbiter's path,
the brand of its command credits and the port's evidence of a frame).

`Station::command` consumes a `StaRequest` together with its unique command
credit. Construction returns separate Connect, background-scan and Disconnect
credits, bound to the installation and interface by their types. A refusal
returns the original request synchronously; admission retains its credit
through the operation and terminal delivery. `CommandCompleted` returns the
same request and credit, so the application can issue that kind again. A
pending request or undelivered terminal cannot coexist with another credit
for its kind. Disconnect keeps its independent terminal cell and cannot
overwrite a pending scan result. Lifecycle Connected/Disconnected notices
remain distinct from request completion. A scan result retains partial
observations and names the cancelled-absence limit or the link-ending reason. Correlation is caller data and confers no authority.

After the port's stop, `Station::finish` ends the run in place: every
accepted request ends, what the station holds of the channel goes back to the arbiter, which it is
lent, and the station owes no configuration, key removal or
frame to the stopped port. The port's stop is the end of the run's keys,
its receive rule and its values (HE, EDCA, BSS colour back as before the
start): the station forgets its keys, an operation out included, which
has no end, its configuration and its HE association. A frame out at the finish keeps its place until
its end arrives, across a restart; an operation of the curve engine is not
the port's, and its completion says nothing to the next run, which begins behind it. `Station::poll_output` then gives the requests'
ends and the one lifecycle notice. The group keys that waited ended with their link.

The finish may lie before the arbiter's end of the run or behind it. A lease whose end is not told yet is
the arbiter's until its notice, and the notice goes to the finished station as to every other
(`StaInput::Arbiter`), which keeps the place. The permits of its commands are the last output, once no
command and no operation of the curve engine is on its way. `Station::rested` gives the station that is finished, has both its places home and
gave its permits, or names all that is out and what brings it (`StillOut`); only what it gives has
`restart`, which takes the permits, keeps the profile and resets the rest in place: the restarted station
is idle, as the first run, and takes a Connect at once.

The station keeps no diagnostic counters and holds no sink. The calls that
can lose or drop something (`Station::input`, `receive` and `poll_action`) take the caller's `&mut impl EventSink<StaEvent>`.
They report an RSN
input dropped without a returned error (`RsnInputDropped`: key data that did
not unwrap, fit or install, or a refused unwrap result) and each beacon or
probe response the scan table took (`ScanBssObserved`), a connect's step
(`ConnectStep`, sent at each entry for a sink to keep the changes) and each
frame the scan heard (`ScanHeard`), values of
`events::StaEvent`. A refusal a call returns, such as an EAPOL frame's
`StaRxError` or a preparation refusal the service passes to `returned`, is
its caller's to count and is no event. How many frames or BSSs a scan heard, and
that a new BSS found the table full (`ScanOutcome::Dropped`), are events only.

A deadline past the end of the monotonic clock is that end (`saturating_add`): 64 bits of
microseconds outlast any image, so no operation is refused, and no link ends, for a clock.

`machine::Station` accepts Open or personal credentials: an SAE credential (the
password and its token for the network's name) and a PSK PMK, both derived
before the profile is given. Selection prefers qualified
SAE, including a transition BSS offering both SAE and PSK. Join performs the
selected hunting-and-pecking or hash-to-element exchange; the composition's
fresh-randomness provider gives its Commit's two numbers. Successful peer
confirmation moves the negotiated PMK through association into the four-way
handshake. The provisioned PMK is used only for a PSK offer.

The station's security policy lives in `security.rs`: `StaSecurityPolicy`
names what one request admits, `matches_security` admits a scanned BSS for
one exact mode and `select_association_rsn` chooses the AKM and management
protection; `personal_rsn` chooses the RSN capabilities (SPP A-MSDU capable,
MFPC under management protection, MFPR where the policy takes SAE alone, the RSNXE where it says
something, the group management cipher where the access point names it), whose
RSN element and RSNXE `oer-protocols-ieee80211-wire` encodes (`station::SelectedRsn::rsn`).
**An access point may override its RSN element** (Wi-Fi Alliance, WPA3 Specification 4.0, 2.4 and 15): it shows a
pre-shared key there, for stations that stumble over more, and SAE in a vendor's element beside it. The scan takes one of
them as it reads the frame, the first that the policy admits of RSNE Override 2, RSNE Override and the RSN element, and
keeps beside the record which it was and a digest of all of them (`scan::Overriding`), whose own octets no record has
room for. The request and Message 2 name the element (RSN Selection), each SNonce ends with the cookie that asks the
access point to say all of them in its Message 3, and that Message 3 is compared with the digest. So whoever takes the
stronger element out of a beacon, or changes one, ends the handshake with reason 17, and so does one that puts it in.

**The network's name is asked for in Message 3** where the access point's RSNXE offers it (IEEE Std 802.11-2024, 12.7.6.4),
and to no other the station shows that bit: one that does not know it may refuse a longer RSNXE. A Message 3 without the
name of the Association Request, or with another, ends the handshake and the link. It closes the way of whoever relays a station
to another network of the same password: hash to element and the pre-shared key of a passphrase have the name in their key,
the loop of SAE has not.

**A network may say that its transition to WPA3 is over** (the same document, 9): the KDE comes in a Message 3, and it is
heard of a link by SAE alone. As that link stands the station's copy of the network becomes `StaSecurity::Wpa3`, the
pre-shared key erased, and `StaNotice::TransitionOver` says so, once. So it stays for a Connect to the same network, with
the key or without it, and not for one to another. The station stores nothing beyond its own life.

SPP A-MSDUs are agreed where the access point shows them in its RSNXE (IEEE Std 802.11-2024, 9.4.2.240,
10.11) or in its RSN Capabilities, as the edition of 2020 has it. The station shows them in the old place to
everybody, and in its RSNXE to an access point that does so itself (`SppOffer`).
The scan table keeps each observation's signal level (`None` when the
receiver reported none, ranked below every known level) and its primary channel, with its band,
beside its decoded `ScanRecord` (`scan::BssObservation`). A frame whose DS Parameter Set names no
channel of the band where it was heard, or whose beacon interval is zero, is of no BSS. A connect's scan
admits a BSS into its table (16 records) only when it names the profile's
SSID, so other networks heard on earlier channels never crowd out its own;
a held record is updated by any frame of its BSSID. A background scan
records every BSS. A frame is decoded in the table's free cell, where its
network stays: what is heard of a known one takes its position, and the old
cell is the free one, so no record is copied.

**No step of the station computes a point.** Its SAE exchange
(`join::sae::StaSaeAuthentication`, a sum that changes in the join's place)
asks a curve engine for one operation at a time: `StaAction::Compute` is
started, and `Station::computed` brings its completion. **The right to ask goes with the operation
and comes back with its completion** (`StaTypes::Curve`, one of the station's permits): so nobody asks twice,
and a completion that finds no exchange with an operation out is of one that is no more. It says nothing. The exchange holds a copy of
the credential while its Commit is computed, so neither asks for the profile. Our Commit takes 2
operations by hash to element and 42 by hunting and pecking, the keys 4. The exchange begins with a
hash, so in the first step that is lent the engines (`begin`, in `poll_action`). An
engine that stops, the curve's or the hashes', ends that attempt with `StaSaeFailure::EngineStopped`, which
names it and is no word about the password, and nothing is asked again.

An access point may send its Confirm with its Commit, or while the station
computes the keys. The last such Confirm is kept and read once our own went; a
wrong one ends the attempt then. The station associates right after its own
Confirm in that case.

An exchange that is given up with its operation on its way (a leave, a stop,
`Station::finish`) waits for nothing. The station keeps the one fact that a
completion is still to come, across a restart, and the completion says
nothing. A join begun before it came sends nothing and asks for nothing until
then: the engine takes one operation of the station at a time, and this wait
is bounded by the engine's own limit on an operation.

Two deadlines bound the access point's silence: 4 s from the hand-out of our
Commit to its, 2 s from the hand-out of our Confirm to its. While the station
computes, none runs. An anti-clogging token repeats the same Commit without
extending its deadline. Timeout, peer refusal and invalid confirmation retain
their concrete failure causes.

The station retains up to ten SAE PMKSAs by BSSID and SSID. A repeat connection
uses Open System authentication, names the cached PMKID in its association
request and proves the cached PMK in the handshake. A PSK association uses
neither that PMK nor that PMKID. A cached PMKSA is forgotten with a failed authentication,
association or handshake, and with the access point's farewell by reason 2, 6, 7, 15, 49, 50 or 51
(`StaDisconnectReason::forgets_the_key`), so the next Connect makes another. **An access point that forgot the key**, as
one that started anew has, refuses the association that names it with status 53. The station forgets it too and goes on in
the same join, at the same access point and without a search, with a whole SAE exchange, whose association names no key
(IEEE Std 802.11-2024, 12.6.8.3); so does it where the Open System authentication before such an association is refused as
an algorithm that the access point does not have, status 13. A refusal behind that exchange, and any other, ends the join. Host wire peers validate SAE-only, transition,
PSK-only and cached connections, including the transmitted M2 MIC. They are
not ESP32-S31 hardware evidence.

The local transmitter is `OwnAddress`; a scan record validates its individual
BSS address as `Bssid` before it can enter Join. Authentication, Association,
SAE, the handshake, the connected link and station frame encoders keep those
roles. Wire writers unwrap the octets at the encoding boundary, so beginning
an attempt cannot uncover a previously unchecked address.
Association also retains the advertised legacy rates from Supported and
Extended Supported Rates that the port sends on the channel, in
`StaAssociatedPeer::rate_peer`, alongside the
separate basic-rate set for protection. With none of them there is no association
(`StaAssociatedPeerError::NoCommonRate`), so a linked access point always has a rate.
A network's profile holds what the station asks its access points for
(`StaProfile::phy`, an `association::StaPhyRequest<K>`): the set of formats
it admits and its widest width, checked against the chip's `K::CAPS` when it
is made, in a const item where it is a constant. An empty set, or HE at a
width the chip does not offer, does not build (`tests/ui/phy_request.rs`).
The format is decided once, when the candidate is chosen from the scan
(`association::negotiate`): the highest format the request admits and the
access point offers, HE first (one stream of HE both ways, and an HE Operation that
parses and whose Basic HE-MCS And NSS Set has nothing that the port has not: IEEE Std
802.11-2024, 26.17.1; where the access point has not all of that set itself, by its own HE Capabilities,
`StaPolicy::unmet_he` says whether the demand binds the station or is a fault of the network's that is
disregarded, and the end of the Connect says that it was, `HeDemand`), then HT (HT Capabilities that parse, with a
one-stream MCS), then non-HT; and only then the width, 40 MHz where the request's
ceiling, HT's widths, the access point's HT Capabilities and a channel of ours with that primary allow it. **What the
station can is not what the network runs at**: a network that is able of 40 MHz and runs at 20, for a neighbour's sake, is
joined on its 20 MHz channel by a station that says 40 MHz of itself (11.15.2), and has the duties of one. A network whose Basic
HT-MCS Set names an MCS that the port does not send has no HT or HE station in this one, which joins it
as a non-HT one or not at all (IEEE Std 802.11-2024, 6.5.4.2.4). In a 40 MHz network whose access point
does not allow DSSS and CCK there, the link's rates are OFDM's alone (11.15.8). An
access point offering no admitted format is no candidate: if no access
point of the network offers one, the join ends with `NoAdmittedFormat`
before any frame. What a network asks of its members (the BSS membership selectors of its
rate elements) is held against the format so chosen: HT is met by HT and HE, HE by HE,
SAE by hash to element by every join of ours, and any other by none; the join then ends
with `NotAMember`, which names the number. One that offers HE where the request admits it and has no
such HT Capabilities is no candidate either, in no other format (IEEE Std
802.11-2024, 4.3.16: in the 2.4 GHz band an HE STA is also an HT STA), and
where no other is left the join ends with `HeWithoutHtCapabilities`. The decision (`NegotiatedPhy`) goes with the join to the
request's encoder, which cannot refuse it. The HE Power Capability and HE
UL-MU power elements are the scanned channel's (`ScanChannel::he_power`):
the composition computes one value a channel from its transmit ceiling when
it builds the configuration, and an HE request carries its channel's. They
are the scanned primary's because HE is offered at 20 MHz only. An HE association takes
its HE facts (capabilities, peer state, BSS color) from the Association
Response's HE Capabilities and HE Operation, which must parse and still admit
HE20; the scan's elements chose the request only. A response that lacks,
repeats or malforms an HE element, or asks more of its members than the port has, makes no link:
the station leaves with `HeNotGranted` and never keeps an HT link in its
place; so does a response whose AID or HE parameters lie outside the port's
`HeAssociation`. The HT elements of a link are the response's too, and the scan's chose the request only. A
response to an HT request without HT Capabilities makes a non-HT link where the profile's request admits
one, and where it does not the join ends with `HtNotGranted`. The connection notice and the Connect outcome name the PHY
mode the station associated in. The port's HE state follows the pinned
vendor station's two stages (`StationCommand::He`): before authentication
(and before the BSS's receive configuration) an HE20 join sets the HE BSS
with the color the scan heard and any other join sets `StationHe::Off`. A join of any format to a
network in a set of BSSIDs sets the HE BSS and its set, for the MAC passes the set's beacons beside the
words of HE alone;
after the Association Response, its EDCA parameters and before the link
starts (the 4-way handshake's frames included) an HE20 association sets
`StationHe::He`. The leave of an HE BSS sets `Off` before it leaves the
interface empty. The port's stop ends the HE association; a restart runs on
the next installation, whose MAC starts without one.
Open System authentication (`join::authentication::StaOpenAuthentication`) and the association change in
the join's place, as the SAE exchange does. A retry waits for the earlier attempt's frame to end: the
station has one block for its frames. So the end of a request, or its refusal, is of the request that is
out, and where none is it says nothing. An answer may still complete the authentication before its
request's end arrives.

Open links and pre-key authentication use MAC's disconnect parser. A PMF
association takes a frame to the station alone by the port's evidence (`Integrity`): the MAC opened
it under the pairwise key, and the data engine let its packet number through once. A frame to the
group is verified here, by its MIC element: the IGTK becomes active at the group installation
terminal, and its IPN frontier is the connected state's. Only authenticated management from the
selected BSSID can disconnect that link. Reinstalling the same IGTK keeps its IPN.

**An access point that protects its beacons gives a BIGTK, and from then on the station believes it alone**
(`machine/beacons.rs`; IEEE Std 802.11-2024, 11.52, 12.6.21). Without protected management frames there is none.

| Of a frame in the name of the network | What becomes of it |
| --- | --- |
| a beacon that verifies | it is read as any |
| a beacon without a MIC, under an unknown key, with an old number or with another MIC | it is dropped before the scan and the search for overlapping networks, and told as `StaEvent::BeaconRefused` |
| a Probe Response | it is dropped: anybody can answer in the access point's name |
| a Public Extended Channel Switch Announcement | it is dropped: no clause asks for that, but it would do what a forged beacon can not |

- **Two keys hold at a time**, by their numbers: a renewal brings the next while the beacons go by the one before,
  and the first beacon under the next ends that. An IGTK has none beside it: the first frame under a new one may not
  come before the next renewal, and who left the network could disconnect everybody until then.
- **The first beacon that verifies is held against what the station joined by**: another primary channel, the
  secondary one on the other side, or another name ends the link (`BeaconContradicts`). A network that narrowed to
  20 MHz is no other, and a hidden name says nothing.
- **A silent access point is asked by an SA Query** in place of the probes (11.13), with that procedure's times: it has
  to answer while the station is associated, and its answer is under the pairwise key. So a link stands without a
  beacon that verifies, and one that is not answered is lost. While the station itself is silent, behind a move of the
  network, nothing can be asked: the probes' time runs as it does without a key.
- **The application is told how the beacons are read** (`StaNotice::Beacons`): once as a silence has gone by in which
  some came and none verified, with their counts by reason, and once as one verifies again. A link that is lost then
  says the counts too (`BeaconsRefused`). An access point that signs by another key than it gave is seen so, and a wrong
  key of ours, and neither ends a link that carries.
- Whoever has the network's key can forge a beacon, and nothing covers its Timestamp.

The owner and its software secrets end with the association.

An unprotected class-2/3 disconnect to the station alone, and none to everybody (IEEE Std
802.11-2024, 11.13), starts the existing SA Query procedure,
with a transaction drawn from the source that the step is lent. Requests and responses go
under the installed pairwise key; only a matching protected response ends
the query. Retry and absolute timeout wake independently of receive traffic.
One pending response is retained while control TX is busy; additional peer
requests rely on retransmission. A protected Deauthentication keeps its key
until its TX terminal or preparation refusal, before key removal begins.
These paths have host wire-peer tests; they are not ESP32-S31 hardware
evidence.

Module map:

- `machine`: the station, the types of its values (`StaTypes`) and its host slice tests
  beside the real arbiter;
- `machine::block_ack`: which open Block Ack Action is the access point's to the station. Only those of a transmit agreement are the
  station's: the data engine takes the others and answers them;
- `Negotiator` of `core/upper-mac`: the station's agreements for what it sends, in a place that the
  station makes it in. The composition lends the policy, a `&'static TxBlockAckPolicy` that is checked
  where it is made, in `StaConfig::tx_block_ack` (`None` negotiates nothing). Each association begins it
  afresh, and one admits agreements with an HT access point of a QoS BSS alone. The station carries
  its words: `StationCommand::Watch` as nothing else is owed, by whose end the engine says that a TID
  wants an agreement or that one is idle; `StationCommand::Ask`, `StationCommand::Agreement` at every
  end of a negotiation and of an agreement, and its own DELBA. The window and the BlockAckReqs that
  move it are the engine's;
- `machine::courier`: the station's commands to its engine: a ticket of each kind, the block of
  its frames and the places in which its link's facts and its keys cross, each here or on its way
  (`StationPermits`, below);
- `receive`: what the station takes of the air: a management frame, and the
  EAPOL packets of a data frame of its access point. Any other data is the
  data engine's, and so are the checks of a frame's packet number and of a
  retry: the station has no second one beside them;
- the station's link with its access point lies with the data engine, which hears the access point
  from the link's making on: the handshake's EAPOL reaches the station through it. The station says:

  | Command | When |
  |---|---|
  | `Link`, with what the engine knows of the link | it associated, before any key; the link is held, and protected as its network is |
  | `Release` | on an open network at once. On a protected one the delivery of the first Message 4 does it. Behind one that nobody acknowledged, `LetGo::AsShown`: its end says that the access point has the message all the same, and the station is connected |
  | `Rest`, and `Release` from rest | its network leaves its channel and asked for silence until then; and that time came |
  | `Quiet` | the network's next quiet interval is another than the engine knows, or there is none any more |
  | `Is` | it goes to another channel, and is back: the engine writes the Nulls, and the link's data rests between them |
  | `Link`, with the network's rules of the air alone (`LinkFacts::Follows`) | the access point's beacons announce others |
  | `Unlink` | it left. A protected Deauthentication ends the link itself, however it ends |
  | `Stop` | it left, and nothing more is to go: the interface has no rule, no link and no key |

  A protected network's link is protected from the first moment, so open data
  has no way through it, sent or received; what the network offers before the
  keys waits. The link goes with the association's EDCA set, checked where it
  entered (`SupportedEdca::received`: a window past the interface's largest is
  taken as that largest, an AIFSN below 2 as 2; a set that contradicts itself, or an AIFSN or a TXOP
  limit past the interface's, fails the association,
  `StaDisconnectReason::UnsupportedEdca`, and in a beacon leaves the set in
  force).
  **Each beacon of the network rules what goes behind it.** The network's rules of the air are one value
  (`BssData`): the EDCA set, the protection, the width and the color. ERP protection is each beacon's
  own, and a beacon without the element asks for none. HT Protection is the last HT Operation element's.
  In a link on a 40 MHz channel a PPDU goes at that width only where three things hold, and at 20 MHz
  otherwise, while the link receives at 40 all the same (IEEE Std 802.11-2024, 11.15.4.2): the access point receives 40 MHz; its last
  HT Operation element names the station's own second channel and lets its stations send on both; and the
  operating class that it named last is 83 or 84, the global table's two of 40 MHz at 2.4 GHz. Until it
  names one, in its Association Response or in a beacon, nothing goes at 40 MHz. The threshold of time by which an RTS goes is
  the last HE Operation element's: 0 changes nothing and 1023 ends the rule (26.2.1); a station that
  associated without HE has none. The color is the last HE Operation element's too, and what is sent carries it also
  where its use is disabled (26.11.4); the port is told of another one by itself (`StationHe::Color`), once a change.
  An announced change, in a beacon or in an Action frame, comes with the end of its count, whether the beacon of that
  time is heard or not (26.17.3.4).
  The basic rates and the short preamble stay the association's.
  A network that sets the Spectrum Management bit says the most power that its stations may send at (`NetworkPower`; 11.7.1,
  11.7.5): the Country element's maximum less the Power Constraint, or what a Transmit Power Envelope says. The port is told
  so before the first frame to the network, by each beacon that says another, and as the station leaves
  (`StationCommand::Power`). The request to such a network has the bit too, and the Power Capability element. No other network
  is asked.
  Such a network may ask the station at what power it sends and how well it hears, and is told (TPC Request and Report;
  11.7.7). It may ask for measurements of the channel too: the station makes none, and answers each of a frame's, of which
  there are at most 255, that the channel was not measured, that the time of it has passed, or that it cannot (11.8.7).
  The network's time, by which such a measurement may be late, is kept beside ours (`NetworkClock`): a beacon is read
  some while behind its moment on the air and never before it, so of the beacons of the last five to ten seconds the one that
  was read soonest is believed. How late the access point sent one says nothing, for a beacon names its own time.
  What is owed lies in one place of the station's room (`MeasurementReports`); a later request takes the place of what
  was not answered yet.
  An access point may ask the station to go to another network (BSS Transition Management; 11.21.7). It goes nowhere, and
  answers that it knows of no network to go to, whatever the request says: one to everybody has no answer. What the request
  says of the link's end changes nothing: the link stays until it ends, and the station comes back as from any end. An HE
  station says that it answers so (bit 19 of the Extended Capabilities), which it has to; any other answers too, and does
  not say it.
  **The beacons of a network may come from another** (a set of BSSIDs; 11.1.3.8): the scan has each network that a frame
  tells of, and a link knows both addresses (`NamedBss`). What is always the set's (the channel, the color, the time, a
  switch) is read of the beacon, and the name, the capability, the EDCA set, the power and the group's time of the
  network's profile in it. A beacon without that profile changes none of these, and holds the link all the same, but
  for one that says it tells of all the set's networks. That one, and one of a set of another size or with another name in
  the network's place, is none of the network's: the station does not
  follow a set that changes, the link falls as of an access point that is gone, and the scan finds the network where it is.
  An HE request says that the station is able of this (bit 22 of the Extended Capabilities).
  Every word of the link comes from `Station::poll_action`, before any other command;
- the station's data transmission (the data plane over the port's two
  arenas), the numbers of every frame and the MAC's transmit queues
  are `oer-protocols-ieee80211-core-datapath`'s;
- the transmit decisions of a station's frame go with it (`FrameOrder`): what it is, whether the
  engine seals it, its rate (`management_rate`: the band's lowest before a BSS is known, the BSS's
  lowest basic rate after), how often it goes (seven times, a Probe
  Request once) and until when. A word of where it is brings the same of its Null (`SaysHow`:
  `NULL_TRANSMISSIONS`);
- `join`: Open System and SAE authentication and Association state machines
  and their retry policy;
- `association`: association capability selection from the scan record;
- `power_save`: what the access point knows of the station's power state and
  the TIM's decision. **The station does not sleep**: it tells its access point that it is away where it visits another
  channel, and its radio receives all the while;
- `link_monitor`: how long a silent access point is waited for (`StaLinkPolicy`);
- the station's SAE PMKSA cache, `oer_protocols_ieee80211_core_security_rsn::pmksa::PmksaCache` keyed
  by BSSID and SSID, owned by the station across connections;
- `ftm`, `twt`: bounded requester state and deadlines; their presence does not
  establish a chip timestamp or wake-schedule implementation. The TWT wake
  plan is computed in `TsfInstant`s of one TSF generation the caller tracks;
  its intervals and guards are `TsfDuration`s. A guard that reaches behind the
  epoch is a wake now, and an endpoint beyond the epoch is `BeyondTsfRange`;
- `request`: the listen interval, and the power modes that an application may ask for.

This is not a generic 802.11 frame crate and it is not an ESP32 backend.

`StaAssociationRuntime` has the requests of an association and the wait for their answer. A request that
the access point acknowledged is not repeated until its answer's time is over, for an access point that still has an
association of the station takes that down first, and a second request would cross its answer; one that nobody heard is
followed by the next at once. The end of a request that is not out changes nothing, and an answer is taken
wherever its request stands. A temporary refusal is waited out once, with as many requests behind it as at first; a second
ends the association.

The FTM requester has one session at a time, in an `FtmRoom` that it borrows. `place` lends what may
be asked now: an idle one starts, one that runs is cancelled, and one that ended is read. Its request
goes out as one value that nobody can copy (`FtmTransmission`) and is given back with what came of it,
which is never refused; a session that is cancelled meanwhile ends then, and one that the peer answered
meanwhile goes on, however the request comes back. The value borrows the room too,
so another requester is made there when it is gone. A policy is checked where it is made, with the room
for its exchanges (`FtmPolicy<SAMPLES>`), so a start refuses nothing.
A peer may give more frames than were asked for: the session is complete when its room is full, and
what still comes is stale. A frame that was missed comes again with another token and loses no
exchange, since the times name the frame that they are of.

The exchanges stay in the room, in their order, until the end is read, also those of a session that
failed or was cancelled. Each has the four times as they were taken, t1 and t4 of the peer's clock and
t2 and t3 of ours; the types keep the clocks apart, and one function takes a span of the one for a span
of the other, as if both ran at one rate. An exchange whose times say no way has the reason
(`FtmNoRoundTrip`) and does not end its session. This establishes no FTM timestamp capture and no
calibrated distance.

The TWT requester gives out three values that nobody can copy: a frame to send
(`IndividualTwtTransmission`), an agreement for the hardware to take
(`IndividualTwtInstall`) and one for it to let go (`IndividualTwtRemoval`). Each
is given back once with what came of it, and that is never refused. Its flow is
busy until then: no setup is taken in it. A teardown of the access point, and
the end of the association (`leaves`), end a busy flow as its value comes back,
and an agreement that the hardware took meanwhile is let go again. An answer that
is read before its setup is back counts as that comes, however it did. A flow that
is ended by us lets the hardware go first and tells the access point then. The
requester lies in an `IndividualTwtRoom` that it and its values borrow, so
another is made there when the last of them is gone. A value that is dropped
leaves its flow busy for as long as the requester lives.

Frame parsing/building belongs in `protocols/ieee80211/wire`; ESP32-S31 ordering
and hardware ownership belong in the chip driver; clocks, tasks, DMA wakeups
and network leases belong to the radio runtime; final resource claims and
board composition belong to integration.

The profile's SSID and SAE bodies own their bounded lengths in heapless
vectors. The SSID bound comes from MAC's `MAX_SSID_LEN`. The scan's channels are
a contiguous list of the instance's (`ScanChannels`), so a hole cannot terminate a scan before
its remaining channels, and an empty one is refused where it is made. It and the 40 MHz channels are lent for good
(`&'static`): a composition has them in a constant, or fills a static's place as it starts, for the
country it read, and lends that. A scan asks on a
channel where one may begin to transmit. On one where the domain lets one only listen it sends no Probe
Request to everybody, and neither does the watch over a silent link: it asks the access point alone. If a received BSS
frame omits a channel element, the scan uses that frame's checked receive-channel
configuration from `RxMeta`, including delayed delivery after a lease changed.
The current lease or absence is not a substitute for that captured configuration.

Every Probe Request and every association request says that the station follows an extended channel
switch, and names its operating classes (11.9.1, 11.9.2): the one of the channel that it asks on, and
those of the channels that it scans and of the 40 MHz ones that its request lets it join. A Probe Request has the HT
Capabilities of what the station is: of its link's mode while it has one, else of the most that its
request lets it be.

WMM priorities and TWT flow IDs select exact arrays without numeric
indexing; an unpublished data return retains its checked frame description.
Data writes an open MAC header directly into its proven span, so it fits an
exact-size buffer without a temporary CCMP gap or a second payload move.
The station owns `Counter`, the saturating diagnostic value its data path
and service loop report. It carries no lower-MAC contract, resource capacity
or protocol-state decision.

The crate uses the canonical strict lint block. Compile-time checks use
private functions scoped inside const expressions, with the explicit
`expect(clippy::panic, reason = "evaluated at build")`. Those functions cannot
be called from the runtime path; their checked values remain in closed types.


## Transmit ownership

`StaConfig::listen_interval` uses the checked nonzero `StationListenInterval`
in beacon intervals. Association advertises that exact value; the composition
chooses it together with `StaConfig::power_save`, without a hidden station default.
`StaConfig::access_point_margin`: owner policy 6 dB, supplied by the
composition.

**Which channels a connect visits** (`StaConfig::channels`, `StaConfig::scan_ends`). The scan begins on the
channel of the last link to this network, wherever that link moved to, and goes on in the list's order, each channel
once. Another profile forgets that channel; one that is known as the program starts stands first in its list. The scan
ends as the application says, and the library has no value of its own:

| `ScanEnds` | The scan ends | Joined |
|---|---|---|
| `BehindTheLast` | behind the last channel | the best of all |
| `AtACandidate { from }` | behind the first channel with a candidate at `from` or above | the best that was heard so far |

- It is asked as the visit of a channel is over, so all that answered there are compared.
- A candidate whose level the port did not say ends nothing.
- Beside an access point of ours only a candidate on its channel ends the scan: another would move it.
- **The scan behind a join that came to no link goes to the last channel**, whatever the policy: a short one would find
  the access point that refused first each time. A link makes the next scan short again.

**A silent access point is asked for, and then lost** (`StaPolicy::link`). Its beacons and its Probe Responses
say that it is there. Behind `silence` the station sends up to `probes` Probe Requests, one every `probe`, each
with the network's name, since a hidden one answers no other: the first `directed` to the access point alone and
the rest to everybody. An answer ends that, and the next silence is `answered` long until a beacon comes. A
probe that is due while the station is away or a frame of its own is out goes behind it. Unanswered, the link
ends by `StaDisconnectReason::Lost`, with a Deauthentication for inactivity, and the arbiter hears
`UpstreamFact::Lost`. Each end of a connect or of a link tells it `UpstreamFact::NoLink`: an access point of ours
that gave way to the station goes back. The Espressif stack's values are in
[its policy](../../../../../soc/espressif/family/radio/ieee80211/policy/README.md).

**The network's move to another channel is followed.** Each beacon until the switch counts down to it, and the
first one is told to the arbiter (`UpstreamFact::SwitchAnnounced`), which moves the port with the network. A beacon
that names another primary channel than the station's was sent there: it says that the network went, and not that
it is here. The target is one of the configuration's channels, at 40 MHz one of its wide ones and else its primary
at 20 MHz. Where the station may not go it stays and no beacon ends its link: the silence does.

An Action frame says it too, a Channel Switch Announcement or a Public Extended one (IEEE Std 802.11-2024, 9.6.2.6,
9.6.7.7), counted by the interval that the beacons before it named, so up to one interval late: it does not say when
the last one went. Where the link protects its management frames one of a robust category is taken by its proof alone,
and the Public one, which has none, is as good as an open beacon: it is dropped where beacons are protected.

**The station is silent around that move.** Where the announcement asks its stations to stop transmitting nothing of
theirs may go until the switch (IEEE Std 802.11-2024, 11.8.9). The station tells its engine to rest, and at the time
that the announcement named, always, that this is over, whatever came of the move: a forged one is as good as it says
and no longer. Behind the port's move the engine is silent by itself until it hears the access point there (11.8.8.2),
and so is the station (`Moves::Arrived`). A frame that came before the move is no sign of it. While nothing may go the
station gives its engine no frame, since one would only end by its time; what it owes, a scan's word or an answer, goes
behind the silence. The watch over the link sends no probe and counts on, so an access point that is not heard is lost at
the same time as else.

**The station is silent in the network's quiet intervals** (IEEE Std 802.11-2024, 11.8.3; `machine/quiet.rs`), where the
network manages the spectrum. They bind it from its association on: while the first handshake runs a beacon is read for
its time and its silences alone, as an open one, and a message that the station owes goes behind the interval. Each beacon says all that are to come behind the next one, by up to four Quiet elements, and discards what an
earlier one said of those. One that begins before the next beacon stands, for it was heard of before and a beacon has no
word for it: it counts from one. So does the one that runs, to its end. The element is read of the frame: in a set of BSSIDs it is every network's (9.4.2.44). A Probe Response has it too and is not
read for it: the next beacon says the same. The station reckons the next interval on its own clock, with a time unit in hand at
each side, joins what touches, and tells the engine (`StationCommand::Quiet`), which holds back the chains.

- **An open beacon silences for 100 TU in one go at the most** (`LONGEST_OPEN`, a departure from the clause), and a protected
  one for as long as it says.
- Within an interval the station gives its engine nothing for the network's channel, an SA Query that runs rests, and the
  watch over the link stands still: the access point is silent too. So no interval ends a link.
- A visit to another channel goes on. The word that the station is back, and what a scan does at home, wait for the end.
- **The application is told of a silence that is longer than an open beacon can ask for** (`StaNotice::Air`, `AirStands`): the link
  stands, and what it gives waits until then. It is told of the end too. A shorter one is as a busy channel.
- A move to another channel ends what was said of the last.

**The radio of a connected station sleeps between beacons** where its application says so (`StaConfig::power_save`, which has no
default; `machine/doze.rs`). `PowerSave::Sleeps` names for which beacons it wakes (`Wakes::EachDtim`, or
`EachListenInterval`, rounded down to a DTIM), the lead by which the way back begins ahead of one, and the times of the
protocol (`SleepTimes::DEFAULT`, the vendor's).

| Step | What it waits for |
|---|---|
| awake | nothing keeps it so (`KeepsAwake` names each cause, `Awake` all that hold), and it is home for 50 ms. What is in the arbiter's way is among the causes (`Arbiter::in_the_way`), so beside an access point of ours the station says nothing of a sleep |
| settles | the engine: no data of the link went or came for 50 ms (`StationCommand::Idles`) |
| says that it sleeps | the acknowledgement: without one it says that it is home, and does not try again before another beacon |
| lingers | 5 ms, for what the access point had on its way |
| sleeps | the arbiter's word that the radio hears again (`Arbiter::sleep`, `StationNotice::SleepEnded`) |
| listens | the beacon, 25 ms at the most |
| the group | behind a DTIM that announces it: the engine, as a frame to the group says that no more follows, or 15 ms |

- **A wake for a beacon is no end of it**: it sleeps on behind the beacon and says nothing, for the access point has it asleep yet.
- **It says that it is home** for what the TIM has for it, for whatever keeps it awake, for a sleep that ended before its time
  (somebody waited for the air) or did not begin, and behind a beacon that did not come. It fetches what waits so, and sends
  no PS-Poll. What the station wants of a radio that sleeps it gives the engine at once, which ends the sleep.
- **The next beacon to wake for is counted from the last TIM that was read.** Behind a missed one nothing is known, and the
  station is awake until the next TIM. A missed one is told as `Late` where the radio was not awake by its time, and as `Lost`
  else (`StaEvent::BeaconMissed`).
- **Where the access point names a BSS max idle period** the word that the station sleeps goes again within half of it, its PM
  bit as it was, and the station wakes for an earlier beacon where that half ends before its own. No word goes behind another
  without a sleep between: where no beacon lies within the half it sleeps to the next one. Where a protected frame alone counts
  none goes, for a Null says nothing there.
- **A word that was acknowledged and not read** leaves the access point believing that the station is awake: what it sends
  then is lost until the station's next word. One sign of it is data to the station's own address in the window of a beacon:
  an access point that has it asleep keeps that (IEEE Std 802.11-2024, 11.2.3.6). The engine says then that somebody waits for the
  air, so the next sleep does not begin and the station says that it is home. Without that sign it cannot know.
- While the radio slept nobody could be heard, and the watch over the link does not count it.

**An SA Query begins as its first Request can go**, and its time with it: the standard counts from the beginning, and
leaves that to the station (11.13). What asks for one while the station is silent, away or has a frame out is remembered,
once. One that runs as a silence begins rests with the station and goes on with the time that was left. So no time runs
against the access point in which it cannot be asked, and a forged silence with a forged farewell behind it ends no link.

The interface configuration carries `OwnAddress`; an Open Authentication
request takes it separately from the peer's `Bssid`. Both wrap the MAC
crate's checked `IndividualAddress`, so a request cannot swap the local
transmitter and BSS identities. The test access point admits a request only
after checking its subtype and all three header addresses.

`StaSecurity` names the mode of the network's credentials: `Wpa2` has the pre-shared key's PMK and never takes SAE,
`Wpa2AndWpa3` has it beside the SAE credential and takes SAE wherever the access point offers it, and `Wpa3` has the SAE
credential alone and joins no access point without it.

**A password may have an identifier**, by which a network with several finds it (`SaeStationCredential`; IEEE Std
802.11-2024, 12.4.3), of 32 octets at the most. Each Commit of ours names it, and an access point's Commit that names
another, or none, ends the exchange as `StaSaeFailure::AnotherPassword`. A network that does not know the identifier refuses with
status 123, which is `Rejected`'s. Such a password is one for hash to element alone: an access point without that is
no candidate by SAE, and where that leaves none the connect ends as `StaDisconnectReason::NoHashToElement`, for the
password itself was not tried.

`Station::build` makes the station in the room it is lent (`StationRoom`), where it stays, and
its tables beside it, each cell in its place. It
takes the station's two places with the channel arbiter (`StationResources`)
and returns the station, which holds them, and the three command credits. Its
`GroupCapacity<GROUPS>` proof names how many group keys the port holds at
once; a `const` item evaluates it, and a zero capacity fails the build, since
any later profile may protect its link.

`Station::connect` takes the network: a `StaProfile`, lent, of the SSID, `StaSecurity` and the request of the PHY. Only an
idle station takes one; otherwise the credit comes back with why (`AlreadyConnected` or `Transitioning`), and the station keeps
the network that it has. **The station compares it with that** (`StaProfile::is`: the name, the request, and the security with its
secrets, those in constant time). The same network finds all that was learnt of it: its PMKSAs, the channel of the last
link, and that its transition is over. Of another (`GivenNetwork::Another`), one of the same name with another password
among them, the old one's PMK and SAE password erase on drop, and its associations are forgotten. Every
connection phase is lent the network that its Connect brought, so none has a step without one.

The station encodes every frame in one block, a buffer that the port lent it, and gives it to its
engine with a ticket (`StaAction::Command`). The frame's end brings both back (`StaInput::Ended`),
so its frames go one at a time, and a frame waits for the end of the one before it whatever either
is for. That wait has a bound: every frame says until when it goes. A probe goes until its
visit's listening ends, an Authentication for as long as its response is waited for, an Association
Request and the first handshake's messages until their exchange's deadline, and any other,
a farewell among them, for the policy's `frame`.

Authentication and Association ask for the block before beginning a request;
a beacon, Probe Response or Authentication Response while Authentication's
request waits for it cannot finish an exchange that has not begun.
Association starts its deadline when entered, before its first
transmission; its overdue retry time does not cause repeated polling. Every
four-way handshake step retains the same response deadline while waiting for
its frame, a key or its installation. The first Message 1 sets the one for Message 3,
and none that comes again moves it. Expiry leaves once. An encoding failure leaves
once, and a missing connection is reported as a changed link.

The composition gives the station its permits as it is built (`StationResources::permits`): a ticket
of each kind of command, and the block of its frames, which is the station's for the program's life. A finished station gives them back whole
(`StaFinalOutput::Permits`) once each command that was on its way ended, and takes them for its next
run (`Station::restart`), or the composition does for the station of the next installation: its retirement waits for no block.

GTK wire IDs include zero. IEEE 802.11-2024, 12.7.2 (EAPOL-Key frames),
defines the GTK KDE's two-bit KeyID. Frame addressing distinguishes PTK
and GTK. The pinned
[ESP-IDF parser](https://github.com/espressif/esp-idf/blob/4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d/components/wpa_supplicant/src/rsn_supp/wpa.c#L1064)
also accepts all four IDs. The station names a group key by its ID alone, and the engine finds it
a place of its hardware. The wire ID does not
prescribe a hardware slot layout or narrow the portable WPA2 receive contract. Legacy WPA/TKIP and mesh
key-selection policies are outside this station's supported WPA2-CCMP mode.

`poll_action` drains internal transitions until it produces an action or
reaches an external wait. The Associated action is a join step, delivered
before Connected or handshake work. Disconnect gives an absence that did not begin back at once, waits for
one that is out to end before deauthentication, and waits for a Deauthentication still out instead
of discarding the frame. The bounded transition graph is documented beside `poll_action`.
An unsuccessful or refused scan follows the same Leave path and disables
reception before its terminal notice. A lease terminal received during Leave
preserves pending key removals, deauthentication and configuration; it ends
Leave only when the machine already waits for that lease terminal.

The station keeps with its frame that is on its way the connection's epoch and what the frame is for
(`StaTxTag`); the current state never guesses which operation an
end ended, and the end of an earlier connection's frame brings the block and nothing else. Connected
control admission remains one at a
time; its flags describe pending policy transitions, not completion identity.
Power save
interprets a Null's end as Delivered or Unconfirmed, keeping one of
three states: Awake, Asleep or AwakeUnconfirmed. An unconfirmed PM=0 only
needs reconciliation through TIM when an earlier PM=1 may have reached the
access point. The Null retry budget is a `NonZeroU8` from its constant
definition in the plan that the word brings.

`Station::receive` takes a management frame and an EAPOL frame of the access
point, before the connection and in it. The data engine
(`oer-protocols-ieee80211-core-datapath`) hands both over (`Told::heard`, on loan), an
EAPOL frame once its key and packet number were checked; the station reads it
through `AdmittedData`, which asks for the port's evidence of a protected one,
and judges the EAPOL-Key frame by its MIC and its replay counter. Data is
refused (`RxDropReason::Data`).
Malformed A-MSDU subframes retain their error instead of disappearing from
an iterator.

M3 and protected GM1 are verified and unwrapped in the step that takes them, and the keys go before the answer. While an earlier
answer is out or a renewal runs, the keys wait, in two places, one a kind of message (`waiting_keys.rs`): a third message takes
the place of the waiting one of its own kind and never the other's. An invalid MIC, a counter that was used and key data that is
none are refused by the call's result, which the caller counts, and are no lifecycle refusals. M3 and GM1 share one replay
frontier, which moves as a MIC verifies; the last of each kind is answered in the order in which the two came, at successive
M4/GM2 TX terminals, whatever
their delivery outcomes. A key message whose counter was used is dropped, however
often it is played, and draws no answer. Every M4 mirrors the received
M3's MAC protection; an open M3 produces an open M4 even with an installed PTK.

An unprotected Deauthentication or Disassociation that comes before the first key of an association which
protects its management frames is dropped, as the station may (IEEE Std 802.11-2024, 12.6.17): it may be
anybody's. Where it was the access point's, the handshake's deadline ends the link.

**A draw may be refused.** Without a nonce, or with one of zeros, a handshake, a renewal or an SA Query does
not begin and is not tried with another: the link ends by `StaDisconnectReason::NoRandom`, and the access
point is told.

**A frame that is not made ends as one that nobody heard.** The block of the station's frames has room for
the longest (`STA_FRAME_CAPACITY`). Where one has none all the same, a scan listens without its probe, an
authentication fails by its attempts, an association and a handshake by their deadlines, and a connected
station stays.

**The access point may renew the pairwise key inside the connection** by a
second four-way handshake (`Rekey::Renewal`). The order differs from the first
one's: Messages 2 and 4 go under the key in use, and Message 4 brings the new key, which the engine
puts in the place of the installed one as that is delivered (`Then::Keys`), since the access point
changes its own key at Message 4 (IEEE Std
802.11-2024, 12.7.6.4, e) to g), and 12.7.6.5). The group key comes with it, and one
the station has already is not installed again.

- A Message 1 is taken under the pairwise key alone, in a frame to the station's own
  address: it has no MIC, and one that came open may be anybody's, one under the
  group's key any client's.
- A Message 4 that was not delivered leaves the old key, which the access point
  probably still has: its Message 3 comes again, under a larger counter, and is
  answered. The policy's `message3` after the first the station leaves.
- A Message 3 that comes again while Message 4 is out may bring another group key. Delivered, that
  Message 4 brought the first one: the other is installed then, behind an answer of its own.
- Message 4 ends once the keys are written, and until then the station sends nothing of its own.
- A Message 3 with other elements than the access point's beacon ends the
  connection with a Deauthentication.
- What reaches the station under the new key before it is installed is lost: both
  sides use Key ID 0 (12.6.19).

The station keeps the association's PMK for this (`ConnectedRsn::pmk`) and asks
for no renewal itself.

Every AES operation and every hash of the station runs in the step over the synchronous
engines that the step is lent (`StaLent`, beside the source of its nonces): the key-data unwrap
(RFC 3394, `oer-portable-crypto-modes`'s `rfc3394::unwrap`), in the step that
takes the message, in a handshake and in a connected station alike;
the EAPOL-Key MIC, an HMAC or an AES-CMAC by the suite; the pairwise key's derivation; the numbers and
keys of SAE; the digest of a scanned access point's overriding elements; and the BIP of
received management frames to the group. Those to the station alone the port opened and the data
engine engine counted. A refusal of a MIC drops such a frame like one
that does not verify and leaves its replay state unchanged. The machine stays sans-IO: it names
no hardware type, and a composition may supply a software block or a chip's
accelerator behind the same trait. An engine's refusal fails the unwrap like
key data that fails its integrity check. A Message 1 whose key was not derived is as one that did not
come, and a beacon that was not digested leaves the scan's table as it was (`StaRxError::Engine`). No unwrap is in flight across
inputs.

The installed-key phase before connection uses the same group-only exchange,
under the original D4 M1/M3 deadline. Only a delivered M4 opens the station's application
data. Replacing the keys that wait never extends that deadline. Connected has
no group rekey or repeated-M3 timeout, the renewal's apart: the port guarantees a finite TX terminal,
including watchdog Indeterminate. The AP ends an unsuccessful exchange by
deauthentication. Disabled enters Leave, and no cleanup
operation is sent to a disabled port. The rustdoc of
[`waiting_keys`](src/machine/waiting_keys.rs) links the pinned vendor replay,
group-exchange and TX-callback paths and its empty auth-timeout cancellation.

Station alone issues `LinkEpoch`, before starting Connect: a value its own
counter makes, wrapping at `u64::MAX`. An old epoch equals a new one only
after 2^64 attempts while one of its frames or commands is still out. Ending
a link closes its epoch without issuing another; temporary sleep or a
channel absence does not close it.

A frame that was not sent says why (`FrameEnd::NotSent`). One whose time was over is as one that
nobody acknowledged. Without a link for it (`Unsent::NoLink`) M2 and M4 end the handshake through key
removal and the normal leave path, a join frame ends its join, and a connected station's frame is
as undelivered. Without its key, or with that key's packet numbers spent (`Unsent::NoKey`), every
later frame would be refused too: the link ends without a farewell under it. An unsent connected
group response releases its stage and permits the waiting successor without
a local disconnect.
M4 establishes Connected only as it is delivered: acknowledged, or, while it is out, shown by the access
point's first frame under the key ([the data plane](../../datapath/README.md)). Other
radio outcomes wait for another M3 under
the original handshake deadline; Disabled starts Leave. There is no automatic
M4 retry after an indeterminate result. A repeated authenticated M3 may advance
its replay counter and group material, while the installed PTK and its replay
frontier remain intact. Unchanged GTK material is acknowledged without another
installation; changed GTK material follows the same rules as connected
rekeying.
`Indeterminate` ends the frame; Station treats it as unconfirmed. Neither it
nor `ContentionLimit` trains rate selection.

A barrier waits only the current publication; rate selection ignores every
withdrawal.


## The application's numbers

The core names none of them (`StaPolicy`; no time is zero, by its type). The vendor's, and
where it has none, those that were run on a board:

| Value | Vendor | Source |
| --- | --- | --- |
| `authentication`, `association.answer` | 1 s | `libnet80211.a[ieee80211_sta.o]::ieee80211_sta_new_state`: +0xd1e and +0xdec arm the state timer with 0x3e8 |
| `authentications`, `association.requests` | none; three | ours |
| `association.comeback`, `comeback_margin` | 5 000 and 100 time units | `ieee80211_sta.o`, `sta_recv_assoc` and `sta_assoc_comeback` |
| `sae` | 4 s for a Commit, 2 s for a Confirm | `ieee80211_sta.o`, `sta_auth_sae` and the SAE branch of `ieee80211_sta_new_state` |
| `message1` | not recovered; 3 s | runs with a protected network |
| `message3` | no time of its own; 6 s, two of the board's receive windows | ESP-IDF `4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d` `components/wpa_supplicant/src/rsn_supp/wpa.c`, `wpa_supplicant_process_1_of_4`: one Message 2 and no timer |
| `sa_query` | 200 ms, 1 024 ms; its limit of ten Requests is never reached | `ieee80211_sta.o`, `sta_try_sa_query_process` and `sta_sa_query_process_timeout` |
| `frame` | none; how long a frame without a deadline of its own waits for the air | |
| `link` | in [the Espressif policy](../../../../../soc/espressif/family/radio/ieee80211/policy/README.md) | |

## The width of a link

A station is able of a width, and its network runs at one. The first is said in the Association Request and holds for the
link. The second is each beacon's word, and the link follows it both ways without a new association (IEEE Std 802.11-2024,
11.15.4.2):

- **The network widens**, or goes to the other side of its primary channel: the port goes to that channel
  (`UpstreamFact::Widened`), where the station has it, and the link's frames go as wide as the last beacon allows. A beacon that
  says that frames of the group follow is heard out first: the port goes half an interval behind it.
- **It narrows**: the link's frames go at 20 MHz, and the port stays where it is, for it hears 20 MHz there as well. So a
  network that swings moves the port once.
- **Until the port is there** the access point may send at 40 MHz to a station that hears 20. It sends those frames again.
- **DSSS and CCK** go in a link that is able of 40 MHz only where the access point allows them at that width, whatever width it
  runs at (11.15.8).
- A side on which the station has no channel is not gone to: frames of 40 MHz are not heard then.

## The search for overlapping networks

A link in the 2.4 GHz band whose station and access point are both able of 40 MHz looks for the networks that stand
against that width, and reports them (IEEE Std 802.11-2024, 11.15.5 and 11.15.12; `overlap`). It is a duty of the
link: the machine does it by itself, and neither the application nor the controller hears of it.

- **It goes by the last beacon**: the access point is able of 40 MHz, also while it runs at 20, and takes 20/40 BSS
  Coexistence Management frames. Where it takes none there is no search, a departure that its site marks.
- **One search lasts the interval** that the access point gives, 300 s where it gives none. Its visits are spread
  evenly over it, each one absence, on every configured channel of the band but the own. At its end the report goes,
  if anybody was heard. An access point that asks is answered at once.
- **The absences begin 400 ms apart at the least**, whatever a beacon asks: anybody can send one. What has no room is not
  looked at.
- **A visit asks by a Probe Request that names no network.** A network that hides its name does not answer one. On a
  channel where the domain lets one only listen, and for an access point that asks for longer stretches than an absence
  holds, the stretches are shorter than the standard's and their sum is kept.
- **A report names only configured channels**, whatever number a neighbour's beacon says.
- **The one place of an absence is shared** with the application's background scan, which waits for one visit at the most.

## Design decisions

- **Modem sleep.** Split first: `Connected` keeps only the deciding half, as
  a typed state. Null-frame retries belong to the driver's attempt plan; the
  coexistence part belongs to the radio system.
- **Link loss.** The beacon-loss window pauses during an absence and restarts
  on `LeaseEnded`. In power save it counts expected beacons (from the listen
  interval or DTIM). `StaBeaconLossConfig` and `StaLinkProbePolicy` live in
  `StaConfig` without defaults; the composition supplies the values with
  their `SOURCE`.
- **Pattern A, answer slots.** An `AnswerSlot` is taken for each request.
  Every exit from `AwaitAnswer` carries the slot into an explicit state.
  Cancelling while a request is in flight is legal. `UncorrelatedAnswer` is
  an error only when no slot exists.
- **Pattern B, refusals.** Each command kind has its own refusal.
- **Pattern E, bounded steps.** A `while … take_due` loop has a step limit;
  exceeding it is a contract error. An absence ends no later than
  `listen_end`.

## Responses to lifecycle actions

**The keys go with frames.** A handshake's keys wait in the station (`ConnectedRsn::brings`) for the
next answer of any kind, which they go before: the pairwise key of the first handshake and its group
key before Message 4, a group key before Group Message 2. Those of a renewal follow its Message 4.
The engine erases a key as it wrote it, and the place in which it crossed comes back empty with the
frame's end.

**What the engine does with a group key is the engine's.** The station says what the access point
told it (`GroupWord`), and remembers of each key ID what it said last (`machine/group_keys.rs`): the
same material again, under whatever ID, is not said, since a key installed again would receive again
what it received before, but for a packet number above the one it was told with
(`GroupWord::Raise`; IEEE Std 802.11-2024, 6.5.14.1.4). A Key RSC that is no packet number says
nothing of such a key, and is refused with a new one. An access point
that goes back to an earlier key of the same ID has it installed anew from the RSC it then says; its
message is authenticated and its replay counter is new, so nobody else can ask for that. Which key
leaves for another, and when the older ones go, is told in
[the data plane](../../datapath/README.md).

The keys end with the link: the engine's `Unlinked`, or the end of the farewell that ended the link,
is told once none is there.

A protected farewell needs the link's key. A station that leaves before its first Message 4 went has
given the engine none, and the access point has none either: its farewell goes open, behind the
link's end.

A correctly authenticated M3 that comes again under a larger replay counter
retains PTK. Its GTK follows those same rules. The connected
supplicant answers it with only group work, so a completed handshake cannot
grant another PTK installation. M4 retains the MAC protection of the M3 it answers, including
an open M3 after PTK installation and a protected repeat after a failed M4.
The service reports authenticated-key refusals through `StaRxError::Security`.

The requested ESP-IDF revision
[`7b9cc1ac`, `wpa_supplicant_send_4_of_4`](https://github.com/espressif/esp-idf/blob/7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe/components/wpa_supplicant/src/rsn_supp/wpa.c#L1316)
copies the request's replay counter, constructs the EAPOL MIC and passes the
response to `wpa_eapol_key_send`; that function hands an Ethernet payload to
`wpa_sm_ether_send`. Those functions do not select the 802.11 Protected bit.
The MAC protection rule here therefore follows an explicit project
requirement rather than an inferred meaning of EAPOL's Secure bit. The same
vendor file's `wpa_supplicant_install_ptk` at line 834 guards against repeated PTK installs.

Key actions and the installed group keys' records keep material in the shared
`oer_protocols_ieee80211_contracts_security::Ccmp128Key` owner. Its Debug is redacted and its destructor zeroizes the
owned bytes when a record retires or an unfinished action is dropped.
Material comparison borrows those bytes; this makes no claim about
arbitrary compiler temporaries or copies made inside hardware adapters.

One receive rule is set at a time (`StationCommand::Receive`), with what is done with the
interface's protected frames: the
association's SPP A-MSDU decision, from the join on, and nothing in a scan without a network; the station records the connection attempt it
belongs to, and an old attempt's end brings the ticket without
completing the new transition. A leave ends the rule by `Stop`, which waits for none of them. `StaTypes::ArbiterPath` carries the channel
arbiter's component. Places and leases keep that path and the invariant installation lifetime:
neither another installation nor another arbiter in this one may answer them. The station's right to a
primary lease, and that to an absence, is each one sum (`machine/rights.rs`): the place, the lease that it
was given for, or one that was given back and whose end is awaited. Behind a refusal the station does not ask
again until something came to it.
None of these normal lifecycle paths adds fail-stop behavior.

Module tests exercise stale handshake and rule ends and what is said of a group key.
