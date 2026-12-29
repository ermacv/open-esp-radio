# RSN security

`oer-protocols-ieee80211-core-security-rsn` holds the allocation-free, hardware-independent RSN (IEEE 802.11
robust security network) protocol shared by WPA2 and WPA3 suites. It is
sans-IO and owns no executor, timer, key slot or transmit path: chip role
crates lend each step that computes their synchronous engines (`Engines`) and
execute its typed transmit and key-install requests.

| Module | Responsibility |
| --- | --- |
| `akm` | Key descriptor version, PTK expansion and EAPOL-Key MIC of each `oer_protocols_ieee80211_wire::security::rsn::Akm` |
| `sae` | What both sides of SAE share: the password, the keys and the Confirm; the Commit and Confirm body codecs are `oer_protocols_ieee80211_wire::sae` |
| `sae::station` | A station's three computations: its Commit, the check of the access point's, the keys |
| `sae::responder`, `sae::anti_clogging` | An access point's SAE exchanges with its stations, and the anti-clogging tokens |
| `sae::computation`, `sae::token` | SAE's computation as operations of a curve engine, one at a time: the three parts of an exchange, and a network's password token |
| `bip` | BIP replay over the stateless transform in `oer-protocols-ieee80211-core-security-cipher`; its receive errors add `Replay` to the transform's refusals. A protected management frame to one station is opened by the MAC, and its replay counter is the data engine's |
| `element` | Association RSN element policy and selection of its first supported suite; wire syntax is `oer_protocols_ieee80211_wire::security::rsn` |
| `crypto` | Zeroizing PMK/PTK owners, PSK passphrase derivation and the association security binding |
| `nonce` | Boot-seeded ChaCha20 owner for fresh nonces and a run's group key: a role's `oer_portable_crypto_contracts_engine::random::RandomSource`; a nonce that was drawn and is not zeros (`FreshNonce`), without which there is no handshake |
| `eapol` | Message classification and MIC verification of EAPOL-Key packets the codec checked (`oer_protocols_ieee80211_wire::eapol::EapolKey`), over the octets they lie in; the MIC runs on the engine of its suite, the caller's |
| `frames` | Which EAPOL-Key fields each handshake message sends, the MIC it computes, which elements and KDEs a Key Data carries, and the security elements that are kept, checked as they are copied; the EAPOL-Key layout and its MIC field, GTK/IGTK KDEs, Key Data elements and padding, SAE element IDs and status codes are `oer-protocols-ieee80211-wire`'s |
| `state` | The transition errors of both four-way handshakes |
| `supplicant` | Station orchestration: PTK derivation, the EAPOL-Key MIC and the RFC 3394 key-data unwrap over the caller's synchronous `oer_portable_crypto_contracts_engine::engines::Engines`, lent to each call that needs them, typed key-install requests, response deadlines |
| `authenticator` | The access point's four-way handshake with one client: PTK derivation from the PMK lent to the step, Message 2 and 4 MIC verification, the binding of the station's security IEs, and Message 1 and 3 built over the caller's engine with the key data the access point supplies |
| `pmksa` | The PMKSA cache of both roles: per peer and, for a station, per SSID |
| `sa_query` | The SA Query procedure of both roles, its numbers its owner's: a station asks its access point after an open disconnect, an access point its client after an association request |
| `keys` | Owned CCMP key installs |

`oer-protocols-ieee80211-core-security-cipher` owns CCMP and BIP-CMAC-128 over the
caller's AES-128 engine and the WPA2 key data's place (`key_data::RsnKeyData`);
the software AES-128 engine is `oer-portable-crypto-software-aes`'s, and the CCM,
AES-CMAC, RFC 3394, HMAC, HKDF and PBKDF2 algorithms are `oer-portable-crypto-modes`'. The KDF
and the PRF of IEEE 802.11 (`kdf`, `akm`) are here, over that HMAC. `bip` takes `Aes128Engine` alone.

**A step names no engine of its own**, and an engine's stop is the step's typed end, never a software
fallback and never an answer: a MIC that was not computed is no mismatch, and parameters that were not
digested are neither equal nor absent. What the peer repeats is refused and changes nothing (a Message 1, a
Message 2, a Confirm to the access point); what is spent by then ends (a Message 3 whose key data is
unwrapped, a station's own SAE exchange, a derivation). SAE says which engine it was (`StoppedEngine`). The AAD, nonce and Management MIC element it authenticates
are `oer-protocols-ieee80211-wire`'s (`ccmp::protected`, `bip`). Key data is bounded by
`RSN_KEY_DATA_CAPACITY`. It has no handshake state, replay frontier or clock.

## The access point's SAE

`sae::responder::SaeResponder` holds the exchanges of an access point's
stations, a sum by how far each is, in a room that it is lent (`SaeRoom`). The access point's
role composes it.

- **It computes nothing on the curve.** It asks a curve engine for one
  operation at a time (`oer_portable_crypto_contracts_engine::curve`) and takes the completion
  as an input. How long an operation takes on a chip is **not measured**, in
  hardware or in software; the form does not depend on it.
- **The sequence is the method's, not the password's.** Hash to element: a
  check of the station's point, two multiplications for our Commit, then a
  multiplication, an addition and a multiplication for the keys: six. Hunting
  and pecking has 40 points of an x in place of the first multiplication: 45.
  Another Commit of a station that was answered reuses ours: four; the same
  one again computes nothing. The network's token is three operations, once,
  before the network serves (`sae::token::SaeTokenDerivation`).
- **Our Commit goes after the last of them**, when the keys are there, so no
  station's Confirm can come before them. A station waits for the whole
  sequence: 4 s, as our own station does, are 88 ms an operation by hunting and
  pecking and 666 ms by hash to element, if no other exchange is before it.
- **A stop of the engine ends the exchange** with status 1; the station
  repeats its Commit. Nothing is asked again by itself. Stops, bad points,
  Confirms that do not verify and Commits of ours without a random number are
  counted apart (`SaeCounts`).
- **A Confirm that verifies is its owner's to answer** (`SaeProven`): the
  station is admitted, and our Confirm goes, or it has no place, and it is
  told so.
- **An exchange given up while its operation runs** is gone, and its place is
  free. Its owner asks the engine for no other operation before the completion came
  (`owes_operation` says that one is owed), so that finds no exchange with one out and says nothing.
- **A flood costs a bounded amount**: from the policy's number of open
  exchanges on, or without a free place, a Commit needs an anti-clogging
  token; a point is checked before any multiplication; one operation is out at
  a time.
- **A token keeps no state of a station.** It is the number of its period and
  an HMAC over the station's address and that number, under a key of the run
  (`SaeTokenKey`), and it is good in its period and the next one.

The vendor's numbers for `SaePolicy`: tokens from 2 open exchanges on
(`src/ap/ap_config.h`, `SAE_ANTI_CLOGGING_THRESHOLD`; hostapd 5), a station's
node kept 15 s, a token's key 60 s. Five departures are signed in the code
(`git grep -n "DEPARTURE:"`): our Commit waits for the keys, an answered exchange that does not go on gives
its place to a station with a token, our stored Confirm answers any later one,
a Confirm without keys is dropped, and the token is our own.

A password that a pre-shared key is derived of is a `Passphrase` and a network's name a `NetworkName`, whose lengths
are checked as they are made. `PmkDerivation::new` keeps SHA-1's states behind its
two HMAC pads in its place, with the SSID; `step` takes as many of the 8192 rounds (two blocks of
4096) as its caller says (`RoundsATurn`), in one loan of the hash engine, at most to the end of a block, and
yields the PMK once. How many is the composition's value: it knows what a round takes and whom a turn holds
off. The composition schedules between steps. Completion, a stop,
explicit zeroization and drop erase those states and partial key state;
there is no synchronous passphrase-derivation API. The synchronous `pbkdf2`
dependency is used only by tests as an independent comparison. `SNonceSource`
consumes one 256-bit entropy fill and advances a separate ChaCha20 stream;
both cipher state and buffered keystream zeroize on drop.

A `Ptk` records the suite that derived it, so MIC generation and verification
cannot mix suites. The authenticator takes its suite from the station's
validated Association element, and the supplicant is told what its role chose
(`RsnStaAssociation`), with whether management frames are protected. Both reject EAPOL-Key frames whose descriptor version
differs from that suite.

`oer_protocols_ieee80211_contracts_security::Ccmp128Key` owns temporal-key bytes, redacts Debug
output and zeroizes its storage on drop. RSN copies directly from borrowed,
zeroizing PTK/GTK storage into this owner; lower-MAC installation moves the
same type without extracting an intermediate array. PTK derivation writes
directly into the zeroizing PTK, and GTK parsing borrows the key-data buffer
into a zeroizing GTK. Pending actions and retained station
records use the common owner; adapters and comparisons borrow its bytes.
This covers those owners, not arbitrary compiler temporaries. The software
engine's (`oer-portable-crypto-software-aes`) AES-128 key schedule enables RustCrypto's `zeroize` feature and wipes
on drop; the CCM and AES-CMAC states erase their chaining values on drop. HMAC's keys,
its blocks and the digests on the way are erased by `oer-portable-crypto-modes` and the software
hash engine; what the compressions of the `sha1` and `sha2` crates leave on the stack is not. SAE passwords, password elements,
password tokens and derived keys zeroize on drop. Their
owners do not implement `Copy` or `Clone`, and Debug reveals only a redaction.
Derived keys expose borrowed bytes through accessors.

`oer_protocols_ieee80211_core_security_cipher::ccmp_mpdu::CcmpAssociation` authenticates the QoS A-MSDU-present bit in both AAD and
nonce flags when SPP was negotiated. Without SPP it masks that bit according
to ordinary CCMP. Management MPDUs retain their subtype in AAD and use the
management nonce flag, independently of SPP. The model applies this transform
to transmitted wire bytes and verifies incoming encrypted fixtures; a failed
MIC erases the tentative plaintext before returning the error. Packet-number
allocation and replay admission remain with their separate installed owners.
CCMP transforms borrow a typed `Ccmp128Key` instead of accepting raw key arrays. The CCM authenticator accepts only the closed `Aad` type built from
a decoded MAC header: its four layouts occupy 22, 24, 28 or 30 bytes. It
cannot accept an arbitrary slice whose suffix would escape authentication.

GTK KDE parsing retains `GroupKeyId` in `RsnGtk` and `RsnKeyKind::Group`. The
bits beside the ID are reserved, sent as zero and ignored (IEEE Std 802.11-2024,
12.7.2): the 2020 edition said there that a client may send under the group's key. The
recorded M3 regression in `frames/captured_m3.rs` authenticates and unwraps
a PSK-SHA256 + MFP Message 3 that hostapd sent on a hardware bench. Derived
KDE cases change only its ID to exercise all four wire values, including zero.

Both sides of a handshake pass over the elements and KDEs of Key Data that they do not
understand (IEEE Std 802.11-2024, 12.7.2): the station in Message 3 and Group Message 1, where
an access point with beacon protection sends the BIGTK KDE, which is read, to every station with protected
management frames (12.7.6.4), the access point in Message 2. What has to be there is refused as
before where it is missing, doubled or another.

The station's four-way handshake is one machine, `RsnStaHandshake`, a sum by
phase:

| Phase | Holds | Takes |
|---|---|---|
| no Message 1 yet | the association and the SNonce | a Message 1 |
| Message 3 is awaited | and the PTK of the last Message 1, and whether its Message 2 is owed or said | another Message 1, a Message 3 |
| over | no key | nothing |

`RsnStaHandshake::on_eapol` derives the PTK
in the step that takes Message 1, and verifies, unwraps and parses a
Message 3 in the step that takes it, over the engine it is lent. Nobody signs a
Message 1, so it sets no floor for a counter and keeps out no Message 3: each is
answered, and a Message 3 is verified under the key of its own ANonce, also when
another Message 1 came last (a departure from IEEE Std 802.11-2024, 12.7.6.4, whose
reason stands at `RsnStaHandshake::on_eapol`). A refusal
changes nothing, and key data that does not fit, unwrap or parse ends the
handshake (`RsnStaEapol::End`).

**A Message 3 that verifies gives the connected station at once** (`RsnStaConnected`): the
`RsnConnectedSupplicant`, the keys to install and the Message 4 that is owed. Whoever installs them has no completion to
give back, so none can be wrong. The handshake is over by it and keeps no key: its SNonce would verify the recorded Message 3
again, and the same pairwise key would be installed with its packet numbers at zero.

**A message is made where it goes from.** What is owed is said by its kind and its counter
(`RsnStaAnswer`, `RsnStaHandshake::owed`), and `RsnSigned::write` writes its octets into the front
of the place that it is lent and signs them there, under the key that lies in the machine. An
authenticator's message is written so too (`Message1::write`, `Message3::write`). So no message lies
in an array of its own; the tests' peers make theirs in `RsnTxFrame`, behind the `test-support`
feature.

What comes again behind it is the connected supplicant's.
`RsnConnectedSupplicant::on_message3` authenticates one that comes again under a
larger counter with the retained PTK and gives its group keys and no pairwise one (`RsnGroupKeyInstallRequest`), and
`on_group_message1` those of a Group Message 1, each with the answer that is owed. Both unwrap the key data in the step that
verifies the MIC, over the lent engine, so nobody keeps a frame. A key message under a counter that was used is
dropped before its MIC is computed, an exact repeat too (IEEE Std 802.11-2024,
12.7.2, field d)): an authenticator that did not hear the answer counts on, and a
recorded frame draws none. **A counter is used as the MIC under it verifies**, whatever the key data is: one that brings no
key draws no answer, and does not come again under its counter. A renewal of the pairwise key has one nonce of the
station's from its first Message 1 to its Message 3 (12.7.6.2), so the answer to
a Message 1 that was repeated is good whichever the authenticator takes. The station owns the policy of which keys
wait and the order of the answers.


`BipReceiver` retains the last accepted `BipPacketNumber`, a distinct 48-bit
domain from a CCMP PN. It rejects repeats and rollbacks and commits its
frontier only after MIC verification; repeated delivery of the same IGTK can
only raise that frontier. It is of one kind of key by its type, an IGTK's (4, 5) or a BIGTK's (6, 7), whose
beacons the MIC covers without their Timestamp. It uses upper-MAC's typed `packet_number` mechanism,
shared with CCMP. The IPN frontier is a public value and is not zeroized; IGTK
material zeroizes on drop. No role sends a robust group-addressed frame, and
the sender the tests use is theirs.

IEEE Std 802.11-2024 9.4.2.53 defines the MME's six-octet IPN;
12.5.3.4-.6 require strictly increasing 48-bit IPNs and rejection of a
received IPN at or below the frontier.

The implemented suites are PSK (`00-0F-AC:2`), PSK-SHA256 (`00-0F-AC:6`) and
SAE (`00-0F-AC:8`). The MAC package names them and the negotiated
association (`oer_protocols_ieee80211_wire::security::AssociationSecurity`); this crate
owns only their cryptography, each property an exhaustive match over the
suite.

The crate forbids unsafe code and denies the complete sans-IO panic lint
catalogue. Fixed-size key blocks and validated borrowed fields retain their
array types; owned variable-length bytes use zeroizing bounded vectors.
**What was checked is a type that answers without an error**: a packet is parsed where it lies in the received unit
(`EapolKeyFrame`) and is read there by every step, the elements that are kept know where the first of them ends
(`OwnedAssociationSecurityIes`), and a validated element is its parse (`ValidatedRsnElement`). Whose packet it is the role
decides, which finds the handshake by its sender.

**What an access point announced is compared with its Message 3** (`announced::AnnouncedParameters`): its RSN element and
its RSNXE themselves, or, of one with RSN overriding, the digest of all five of its elements
(`RsnParametersDigest`). An element that overrides where the beacon had none is refused as well. A station's SNonce is a
`SupplicantNonce`, whose last six octets say that it does so; an access point's nonce is a `FreshNonce`.

**The groups that a peer names as rejected are the keyseed's salt** in both roles, in the order received (IEEE Std
802.11-2024, 12.4.5.4). The station names none, since it offers one group.

**A Confirm may come before our keys** from a station that begins anew within one exchange: our Commit serves its other
Commit again, and it may answer a first copy that was still on its way. The responder keeps the last one that came and
reads it as the keys are there (`SaeResponder::read_early`). One that does not verify says nothing to anybody. A Confirm
of a station that has no Commit of ours is dropped.

SAE has no arithmetic of the curve here: `sae/numbers.rs` hashes, and the
points are operations of a curve engine. An engine may let a product's time tell of its scalar, as the S31's does by
some microseconds, so what a product's scalar is matters: the network's token and the password element are multiplied by
numbers that everybody can compute (the hash of the two addresses, the peer's scalar), and what is secret there is the
point. The two secret scalars, the mask and our own random number, are drawn for one exchange and serve no other. A
secret decides no branch: the point a round of hunting and pecking
found is kept by the engine contract's `Candidate`, and read after the last
round. The two sums modulo the order are `curve::Scalar`'s. The tests compute SAE a second time with `p256`'s whole points
(`sae/whole.rs`), a peer that shares no step of the product's computation.
Tests retain local allowances for assertions and fixture construction. The
`test-support` feature exposes the peers' messages only for caller
regressions.

An access point renews the pairwise key by a second handshake inside the
association. `RsnConnectedSupplicant::on_message1` takes its Message 1 and
owes Message 2, whose Secure bit is Message 1's; the keys in use stay. Its
Message 3, verified under the new PTK, gives `RsnPairwiseKeys`: the new
pairwise key, the group keys and Message 4, which the caller sends under the old
key before it installs them (IEEE Std 802.11-2024, 12.7.6.4, e) to g)). From that
Message 3 on the supplicant authenticates and unwraps under the new PTK alone.
Message 1 has no MIC, so its caller takes one under the pairwise key only. The
supplicant holds no PMK: the step is lent it.

The access point's handshake with one client is
`authenticator::RsnApHandshake`, a sum by the message it stands at: Message 1
with its ANonce, or Message 3 with the PTK a Message 2 proved. It holds no
PMK: `on_eapol` is lent the key of the step, and the binding taken at the
association says whether that key is the one the station's security elements
were bound under. It has no clock: when a message goes again is its caller's.

`message` takes a new and larger Key Replay Counter for every transmission, a
repeat included, beginning at 1; a counter is never handed out twice, but only
a transmission whose frame was built is awaited: a Message 2 or 4 may
answer any of the latest `RSN_AP_REPLAY_WINDOW` built transmissions of its
step, so a repeat never invalidates an earlier frame the station may
have answered, and a frame that failed to build is neither awaited nor evicts
one; other counters are refused as stale peer input. The window closes when
the step completes: a later Message 4 neither authorizes nor installs a key
again. Message 3 carries as its Key RSC the packet number the caller names,
the last one the installed GTK has handed out. An SAE association's Message 1
names its PMK by the PMKID KDE.
