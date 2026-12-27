# IEEE 802.11 upper-MAC state and policy

`oer-protocols-ieee80211-core-upper-mac` holds the transmit decisions that lie above the
[lower-MAC port](../../contracts/lower-mac/README.md): one port submission is one hardware
transmission attempt, and everything above it is decided above the port, once for every
backend, the contention draw among it (the [data engine's](../datapath/README.md)). The
package is sans-IO: completions and the radio time enter as values,
decisions leave as values, and nothing waits.

| Module | Decides | Inputs |
| --- | --- | --- |
| `rate_control` | The rates of a peer's data: the whole retry plan of an MPDU sent alone, the rate of an A-MPDU and the profile of the peer's sounding reports, one controller per peer (a station's access point, each station of an access point), learning from each exchange, starting from the `LinkMetric` (signal over the noise floor, required) of the frame that made the link | `RatePeer`, the width that may go now, `SingleOutcome`, `AggregateOutcome` |
| `protection` | What goes ahead of each PPDU (`Ahead`): RTS/CTS or CTS-to-self and the control-frame rate, as the port's `Protection`, at once, by the TXOP's time or by an aggregate's length, and how wide the PPDU behind it may be, with the BSS facts it reads (`BssProtection`, `BasicRates`) | `BssProtection`, dot11RTSThreshold, the PSDU's length, how the TXOP lasts against the network's threshold (`Txop`) with an answer at the rate that the BSS's basic rates give |
| `block_ack` | What a `BlockAckReport` tells of the frames sent (`Told`), nothing of those before its start, and its bits of numbers that did not go (`EarlyBits`); the negotiation of the agreements for what is sent to a peer (`Negotiator`); the receive agreements of an interface's peers and their reordering | `BlockAckReport`, received ADDBA, DELBA and BlockAckReq frames, which TIDs want an agreement or are idle |
| `management` | The attempt budget of a management frame: seven for unicast (dot11ShortRetryLimit), one for broadcast; and its rate (`management_rate`) | a legacy rate; the band and the BSS's `BasicRates` |
| `phy_mode` | The PHY of one association, its format and width (`PhyMode`), and the decision a join takes before its request (`NegotiatedPhy`), whose elements it carries | `AssociationCapabilities` |

`RateControl` is told a `NonZeroU16` transmission count with `MpduOutcome`
for an ordinary MPDU, or a checked `BlockAckTally` for an aggregate. A tally
cannot contain zero attempts or more acknowledgements than attempts. What is such
a lesson is read in one place, the contract's own `alone_left` and `aggregate_settled`: an MPDU
sent alone teaches once, as it leaves its queue, delivered (`AloneLeft::Delivered`) or given up by its
plan or its time (`AloneLeft::GivenUp`), with all its transmissions that were on the air; an aggregate
teaches at each of its ends that says something of the channel. Every controller
takes both; a link without aggregates never has their lesson.

A controller lies in the data engine's link of its peer: it is made with the link (`RateControl::new`)
and ends with it. It is asked with the width that may go now, because that is a fact of the moment: a link
made at 40 MHz whose channel, or whose network's rules, leave it 20 is answered with the same MCS
at 20 MHz. The record behind the answer stays, and so 40 MHz are back when the channel is.

`RatePeer` retains the nonempty `NegotiatedLegacyRates` from both rate elements,
including non-basic rates. This set bounds legacy data, control and retry
fallback on every PHY. An association with no recognized legacy rate is
refused; a non-HT `PhyMode` alone does not imply OFDM support.

`management::management_rate(band, Option<&BasicRates>)` derives the
management/group rate above the driver: the lowest advertised basic rate
the band admits. Without a known BSS it selects DSSS 1 Mb/s in 2.4 GHz or
OFDM 6 Mb/s in 5 GHz. A supplied empty or incompatible set refuses TX;
6 Mb/s is selected before 11 Mb/s CCK when both are basic. The caller wraps
the result in `management::unicast` (at most seven attempts) or
`management::broadcast` (one), a port `ManagementTxPlan` that keeps that rate
for every attempt. `BasicRates` reads the wire's Supported Rates codec
(`oer_protocols_ieee80211_wire::rates`), as `NegotiatedLegacyRates` does.

## Parameters and profiles

What differs between implementations is a parameter, never a branch on a
vendor: a peer's `RateControl`.

[`oer-soc-espressif-family-radio-ieee80211-policy`](../../../../soc/espressif/family/radio/ieee80211/policy/README.md)
supplies the Espressif values recovered from the vendor stack.

Control-rate selection starts from the first eligible advertised basic rate.
When none is eligible it starts from the ERP mandatory set's compile-time
checked head; its selection fold always has a candidate. It then chooses the
fastest candidate no faster than the data rate, or the slowest candidate when
all are faster, applying the BSS preamble rule afterward.

The crate uses the canonical strict lint block.

## Protocol state

`block_ack` owns the agreements of both directions.

`negotiator` has those for what we send to one peer, the same for a station and for an access point:

| Input | What follows |
| --- | --- |
| the association begins (`associate`) | every TID is open, or closed where it admits no agreement |
| the engine says that TIDs want one (`wants`) | the first of them is negotiated. The others say it again behind that |
| the request's end (`asked`) | delivered: the answer is waited for by the policy's time. Unanswered: it costs an attempt. The next is due after the policy's interval. Not sent: the TID is open as before, and the engine says again that it wants one |
| no answer (`tick`) | it costs an attempt, and the last closes the TID until the next association |
| the peer's ADDBA Response (`heard`) | its window and no more than ours, a refusal that closes the TID, or a grant that cannot be used, which closes it and owes a DELBA |
| the peer's DELBA as the recipient | the TID is open again; one of the TID that is negotiated is of an agreement before, and changes nothing |
| the engine says that agreements are idle (`idle`) | they end, and a DELBA is owed: of reason TIMEOUT where the peer's Block Ack Timeout was over, of END_BA where our own shorter time was (IEEE Std 802.11-2024, 11.5.4). Their next data asks again |

It owes in this order: the engine's word of each end (`tells`), a DELBA (`delba`), a request (`asks`), and with
nothing of these the TIDs to watch (`watch`).

Of the receive agreements `recipient` negotiates one agreement (ADDBA parameters, typed
refusals, inactivity and the reorder gap) and `banks` owns the agreements of
one interface's peers, their retained frames and the replies they owe. A
window a stranger moved goes back to its peer's next frame, by the frame's
packet number or, without one, by the vendor's rule
(`RxBlockAckSession::arrives`). An
agreement names its peer and TID (`RxLane`). `banks` reads no frame: its
caller says whose a frame is and which number it has, beside its owner, a type
parameter the agreements know nothing of. It writes through the port's link
writes lent to a call (`LinkCommands`). Every agreement is granted the whole
window, a frame that its caller retains in the last place (`RxDisposition::Retained`) makes
the oldest hole give way, a frame that its caller cannot keep (`Stay::Never`) is never
retained and begins its window behind a hole, one peer has at most a share of the banks
(`BankShare`), and a reply has a place for each peer and TID, so none is
dropped: written, it is that place's until it went, and is owed again when it did not. `ccmp` owns transmit PN allocation and receive replay frontiers for every
CCMP user: one strictly increasing `CcmpReplayFrontier` per lane, borrowed by an admission
candidate until commit: a TID's data under a key, and all the protected management frames of a
peer in one; key material, headers and PN values are wire vocabulary.
`sequence` owns the transmit sequence spaces (`SequenceCounter`) of the station and the access point. `duplicate` owns
receive duplicate history, asked before a frame's checks and told once they
passed, `fragmentation` the MSDUs that come in fragments, a context each of its owner's
memory (which fragments make one MSDU, and what a new one does when every
context is taken; there are `LEAST_CONTEXTS`, three, at least, as the standard asks, or it
does not build; a whole MSDU is its context, lent out to its reader,
so its frame is read from its name), and `receive` a station's reading of a data MPDU.
`qos` classifies outgoing Ethernet frames into user priorities and access
categories and downgrades an access category under admission control. The marking is a
request; the station decides the final priority before it takes a number: a link without QoS
sends best effort, and a category whose admission control is mandatory is closed to the
station, which holds no admission, so the frame takes the canonical priority of the next
lower open category. That priority names the frame's TID, its sequence space and its access
category together. A changed ACM applies to the next MSDU; a numbered one keeps its TID.
`monitor` selects the frames a monitor keeps
and revalidates a retained injection request; the channels it visits
(`monitor/channels.rs`) are outside the build. These owners accept decoded wire
values and retain no executor, HAL or chip dependency.

A TX Block Ack session asks for a window of 64 frames at most. It holds no number of the data:
the window's head, what was delivered of it and the BlockAckReq are whose who numbers the frames,
the data engine's.

`packet_number` supplies checked 48-bit advancement and a borrowed commit
frontier to both CCMP and RSN's BIP owners. Its value parameter keeps
`CcmpPacketNumber` and `BipPacketNumber` distinct; a candidate cannot outlive
or be transplanted to another frontier. Cancelling a candidate advances
nothing. BIP transmit candidates commit only after frame protection succeeds;
receive candidates commit only after authentication.

## What stays outside

The planner holds no frame bytes. The caller encodes each MPDU's sequence
number and reserves its CCMP PN with the key's unique `ccmp::CcmpTxPacketNumber`.
An allocator is a new key's (`CcmpTxPacketNumber::of_new_key`), made as the
key is installed and kept with it: whoever holds the installed key holds its
numbers. There is no continuation or reset API.
The backend formats that supplied PN at the first protected transmission;
a retransmission sends the same MPDU and keeps both. `allocate_batch`
reserves all fresh subframe numbers atomically before an aggregate handoff. The
receive reorder buffer is `block_ack::reorder::RxReorderBuffer`. Adaptive
rate control, which chooses a frame's first rate from the reports, is the
caller's.

`block_ack::batch` returns each
retained MPDU exactly once. Its `next_completion` returns a typed
`MissingCompletion` with the unchanged completing owner if a retained entry
is absent; the caller keeps that owner and its remaining frames. The reorder
admits an MPDU before it takes it (`RxReorderBuffer::admit`,
`AdmittedMpdu::take`): a refusal leaves the window as it was, and the taking
has none.
The family rate controller selects rates above the backend. Protection
selection stays here and passes its exact control-frame rate to the port.

## Known defects

- **Low:** `ccmp.rs` has `impl Default for CcmpRxReplayState`.

The receive agreements' `receive`, `block_ack_request`, `offer`, `tick` and
`end` take the caller's `&mut impl EventSink<RxBlockAckEvent>` and report the
requests, reorder decisions with their held, released and missing counts, and
agreement start and stop; the store holds no sink. With `()` no event is
built. The caller owns all
resulting diagnostic counters. No event changes an agreement, receive
disposition, gap deadline or frame owner.
