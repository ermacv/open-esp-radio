# IEEE 802.11 protocol boundaries

These packages contain portable wire formats, MAC mechanisms, role policy,
service contracts and security. Chip drivers implement the lower-MAC port;
the installation machine decides every transition of a port's installation,
and the runtime's `drive` carries its steps out on the port.

| Module relative to this directory | Responsibility |
| --- | --- |
| `wire/src/block_ack/frame.rs` | Block Ack Action (ADDBA, DELBA) and Compressed BlockAckReq codecs |
| `core/upper-mac/src/block_ack/session.rs` | One TX agreement, negotiation generation and alarms |
| `core/upper-mac/src/block_ack/originator.rs` | Per-peer/TID TX agreements, shared Dialog Token sequence and negotiation retries |
| `core/upper-mac/src/block_ack/reorder.rs` | One receive agreement's bounded reorder window and slot release |
| `core/upper-mac/src/block_ack/recipient.rs` | One receive agreement's ADDBA negotiation, inactivity and reorder gap |
| `core/upper-mac/src/block_ack/banks.rs` | An association's receive agreements: ADDBA, BlockAckReq, DELBA, retained frames and owed replies |
| `core/upper-mac/src/fragmentation.rs` | MSDUs in fragments: which make one, their contexts and the refusals |
| `wire/src/ap/profile.rs` | Explicit AP advertisement values |
| `wire/src/station/association.rs` | Association capability types, validation and encoding |
| `wire/src/station/management.rs` | Probe/authentication management codecs |
| `wire/src/ap.rs` | AP management/data codecs and protected management envelopes |
| `wire/src/security.rs` | Link protection, negotiated association security and the elements a BSS advertises |
| `wire/src/security/rsn.rs` | RSN element and RSNXE syntax, encoders and AKM suite vocabulary |
| `wire/src/station/security.rs` | The RSN element and RSNXE of a station's association request |
| `wire/src/eapol.rs` | EAPOL-Key packets (checked view, encoder with its MIC field and MIC input), Key Information, GTK/IGTK KDEs, Key Data elements and padding |
| `wire/src/ccmp/protected.rs` | A CCMP-protected MPDU's checked view: its AAD, CCM nonce and the protected body's range |
| `wire/src/bip.rs` | The BIP-CMAC-128 Management MIC element: received view, in-place append and the octets its MIC covers, and the IPN encoding |
| `wire/src/element.rs` | One complete information element: identifier, length and body |
| `wire/src/sae.rs` | SAE Commit and Confirm body codecs (byte values of scalar, element and confirm) and SAE extension element IDs |
| `wire/src/status.rs` | Status and reason codes |
| `wire/src/tsf.rs` | The Timestamp field and the time unit |
| `core/roles/sta/src/security.rs` | Station security policy: candidate admission and RSN selection |
| `core/roles/ap/src/security_policy.rs` | Access point security policy and its advertised elements |
| `wire/src/data.rs` | MSDU fields (`MsduHeader`, `MsduParts`), data encapsulation plans, MSDU and A-MSDU decapsulation |
| `wire/src/station/data.rs` | Data codecs, with A-MSDU framing in `station/data/amsdu.rs` |
| `wire/src/sequence.rs` | Twelve-bit sequence numbers: the checked Sequence Number subfield |
| `core/upper-mac/src/sequence.rs` | Modulo-4096 sequence arithmetic (`SequenceSpace`) and the owner of one transmit sequence space (`SequenceCounter`) |
| `core/upper-mac/src/ccmp.rs` | CCMP transmit packet numbers and the receive replay frontier of every CCMP user |
| `contracts/security` | The CCMP-128 temporal-key owner that RSN, the port, a backend and the cipher of the port's models share |
| `core/security/rsn/src/pmksa.rs` | The PMKSA cache of the station and of the access point |
| `core/security/rsn/src/authenticator.rs` | The access point's four-way handshake |
| `core/security/rsn/src/sae/responder.rs` | The access point's SAE exchanges |
| `core/upper-mac/src/duplicate.rs` | Peer-scoped receive retry history |
| `wire/src/qos.rs` | User priorities and access categories |
| `core/upper-mac/src/qos.rs` | Admission-control downgrade of an access category |
| `core/upper-mac/src/monitor.rs` | The frames a monitor keeps |
| `core/arbiter/src/working.rs` | The leases of the station's and the one move of the radio that is out |
| `core/controller/src/lib.rs` | The radio's controller over its roles and the application's policies |
| `core/roles/sta/src/port.rs` | The station's tokens on a lower-MAC port and its numbered pairwise key |
| `wire/src/channel.rs` | Validated 2.4/5 GHz channels and 20/40 MHz geometry |
| `contracts/lower-mac/src/regulated.rs` | The regulatory view of a channel: the frequencies it occupies (`RegulatedChannel`) |
| `wire/src/channel_switch.rs` | Channel Switch Announcement parsing and encoding |
| `wire/src/phy.rs` | Validated non-HT, HT and HE SU rates |
| `wire/src/rates.rs` | Legacy rates of the (Extended) Supported Rates elements |
| `wire/src/frame.rs` | Frame Control with named subtypes, the address prefix every MPDU begins with, the data/management MAC header codec, Sequence Control access and the QoS Control field |
| `wire/src/management.rs` | The management MAC header, Capability Information and probe requests |
| `wire/src/beacon.rs` | Beacon encoding, DTIM/TIM stamping and template element edits |
| `wire/src/monitor_injection.rs` | Header geometry of a monitor-injected MPDU |
| `wire/src/extensions/wmm.rs` | WMM AC parameters and vendor IE parsing |
| `core/roles/sta/src/events.rs` | The station core's events: dropped RSN input, scan table outcomes |
| `core/datapath/src/events.rs` (`DataEvent`) | The data plane's events: lost data and how each aggregate settled |
| `core/upper-mac/src/block_ack/banks.rs` (`RxBlockAckEvent`) | The receive agreements' events: the requests, reorder decisions, agreement start and stop |

Frame builders, sequence owners and reorder windows use
`wire::sequence::SequenceNumber`, validating the twelve-bit range at
construction. Raw register fields convert at the chip boundary.

A receive reorder window waits at a vacant head between inputs. An MPDU is
admitted, which changes nothing in the window, its frame is put into its slot,
and it is taken, which cannot refuse. Each released MPDU goes to a closure that
the operation is lent, in sequence order: a place in the window is the distance
from its start, so the walk is the order and no list is built. Physical
positions are relative to the window head: `sequence % capacity` would alias
distinct sequences around 4095→0 when the capacity does not divide 4096. An
MPDU at the window's start whose successor is not buffered passes at once: it
needs no slot, and none is checked.

The upper MAC's QoS module classifies traffic and downgrades access
categories over the wire's priority values. The caller
supplies traffic intent to the port; the backend lowers its checked access
category to a hardware queue. Parsing a WMM Parameter Set acquires no
admission. AP encoders take an explicit advertisement and channel: a 5 GHz
beacon or Association Response carries neither a DSSS Parameter Set nor ERP,
and a beacon refuses a 5 GHz advertisement containing a DSSS rate. Chip AP
profiles supply their own advertisement values.

[`core/arbiter`](core/arbiter/README.md) decides the channel
of a port shared by a station and an access point. The upstream BSS chooses it, and the AP follows, by
`ApFollowPolicy` no oftener than it says. Where one may transmit is no question of the arbiter's: an
instance's channels are made once of the regulatory domain and the chip (`contracts/lower-mac`,
`instance`), and those of an instance with both roles are all ones where its AP may be. The
coordinator turns upstream channel switches into AP announcements and one
port retune. Its search policy schedules upstream searches between AP TBTTs.
It takes facts and returns actions for the port owner to execute.

[`core/controller`](core/controller/README.md) composes the arbiter and the roles' machines, one a radio: it
decides whether the radio runs, what is tried again and when, and what the application is told.

[`contracts/lower-mac`](contracts/lower-mac/README.md) holds only the peripheral boundary: the radio's life,
the rights of an installation's places, the receive rules, the transmit side, the port's facts and its
capabilities. One submission is one
hardware attempt; data goes through the port's transmit side (`TxPort`),
whose buffers and their book are the port's: the engine lays each frame
by copy, publishes, settles and withdraws, and sees no buffer. The engine draws each chain's EDCA contention above the
port, and the backend writes the count it is given. The port depends on
no core. [`core/upper-mac`](core/upper-mac/README.md) owns the seam of a
peer's data rates, the reading of a BlockAck, protection and the BSS basic
rates, management budgets and the association PHY mode. [`core/datapath`](core/datapath/README.md) holds the data plane over
the port's transmit side, the Sequence Numbers of an interface and of its links, and the
MAC's transmit queues. The upper MAC's
`block_ack/banks.rs` owns an association's receive agreements and reordering.
Its `ccmp.rs` is the one owner of CCMP numbering: the receive replay frontier
(`CcmpReplayFrontier`), a lane of a key's data and one of its management frames, and the transmit
packet-number allocator, which numbers each fresh protected MPDU before the port takes it. Both lie
with an installed key in the data engine; the backend encrypts with the
supplied number. Its `sequence.rs` owns the transmit sequence spaces of every
role. Espressif policy parameters live in
[`oer-soc-espressif-family-radio-ieee80211-policy`](../../soc/espressif/family/radio/ieee80211/policy/README.md).

ESP-NOW's wire formats (the wire's `extensions/espressif`), NDP
Announcement (the wire's `ndpa.rs`), Trigger frames (`trigger.rs`) and the monitor's channel sequence
(`core/upper-mac/src/monitor/channels.rs`) are kept as sources outside the
build. ESP-NOW's own package is at the tag `legacy-unbuilt-2026-12-08`.

The cores and the runtime keep no counters or diagnostics of their own work.
An owner (the station, its data plane, the receive agreements) takes `&mut impl oer_portable_records_contracts_events::EventSink<E>` as a call
parameter and reports what it dropped, refused or decided as a value of its
own event type `E`; it never stores the sink. The station service holds the
sink its composition chose (`O: StationEvents`, by default `()`) and lends it
to each call of its cores. One fact is reported in one place: a refusal or
result a call returns is its caller's to count, and an owner reports only what
it decides and absorbs. What an event becomes, the time it is bound to and
how it leaves the device belong to the composition or image; `()` keeps nothing and
builds no event. No IEEE 802.11 package depends on
`oer-portable-records-contracts-observer`, `oer-portable-records-trace`, transport
serialization or HIL. Counts that decide protocol behaviour (packet numbers,
replay frontiers, retry and probe budgets, beacon deadlines) stay in their
owners.

The [`runtime`](runtime/README.md) holds the pumps that carry the cores'
steps out on the port: `installation::drive` for the [installation
machine](core/installation/README.md) and `data` (`wait` and `turn`) for the
[data engine](core/datapath/README.md). It decides no protocol question and
neither parses nor builds frames; it depends on neither `wire` nor
`core/security/cipher`. Each step that computes is lent the composition's synchronous engines, AES-128's
and the hashes' (`oer-portable-crypto-contracts-engine`'s `Engines`), with one kind of stop, which ends the
step as its typed end. The cores never wait. `cargo test -p oer-tools-test-layers` checks both,
and that `core/security/cipher`, `contracts/lower-mac` and `testing/model` take only the layers below them.

The [RSN crate](core/security/rsn/README.md) separates secret ownership and derivation
(`crypto`), packet views and MIC handling (`eapol`), wire formats (`frames`),
handshake transitions (`state/supplicant.rs` and `state/authenticator.rs`)
and their orchestration on both sides (`supplicant` and `authenticator`),
and the PMKSA cache of both roles (`pmksa`).

Portable AP `service` retains one peer storage owner and separates peer,
security, Block Ack, management, transmit and power-save operations into
child modules. Station association parsing and link policy live in `core/roles/sta`;
chip representation stays below the port.

Module namespaces do not create independent owners. Tests live beside their
owner or at the shared protocol boundary. See the
[architecture](../../docs/architecture.md#layers) for the layering contract.

`ieee80211/wire` depends on `oer-portable-values-wire` and the IEEE 802 wire, which
holds the addresses, alone; it holds no state, profile or
regulatory decision. A scan record holds what the frame carries, such as the
DS Parameter Set's channel when present (`scan::ScanRecord::ds_channel`).
Scan results and connected beacons hand their ERP elements over as one
checked view (`protection::ErpElements`): every ERP Information field in
frame order, or a typed error for a damaged element. The station decides the
rest: a scan observation's signal level as `Option<Dbm>` and its channel with its band (the
DS Parameter Set's or else the receiver's), and one ERP fold for scan
results and beacons alike. Within a
frame every asserted bit counts, damaged elements ask for Use Protection and
long preambles, and each beacon replaces the last one's requirements
(`sta::association::erp_protection`). The station also chooses the RSN
capabilities of its association (`sta::security::personal_rsn`) that the
codec encodes (`station::SelectedRsn::rsn`).
