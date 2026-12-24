# Radio contracts

A radio contract is what the logic of one radio protocol and the backend that
executes it agree on, so that neither knows the other: a chip, a family driver
or a host model is behind it. It is a package under `contracts/`; its traits
are called ports in the code. Everything above a port is written once for every
backend; everything below it is the backend's. The contracts are not frozen;
this page states the principles they follow. The shared vocabulary is in
[`oer-protocols-radio-contracts-installation`](../protocols/radio/contracts/installation/README.md), the Wi-Fi port in
[`oer-protocols-ieee80211-contracts-lower-mac`](../protocols/ieee80211/contracts/lower-mac/README.md).

## Placement follows hardware autonomy

Work the backend performs without software on the air timeline
(acknowledgement turnaround, FCS or CRC, hardware retransmission, hardware
ciphers) lies below the port. Work that software decides (retry policy, rate
selection, reordering, sequence numbers, scanning, beacons, power-save policy)
lies above it, in portable code, once for every backend: no backend reports
that it does such work itself. For IEEE 802.11 one publication is one hardware
transmission attempt, and the caller chooses the retry plan and draws the
contention; the backend writes the count it is given. The core allocates protected MPDU packet numbers
before handoff; the backend formats the supplied PN with the installed key ID
in the CCMP header, which retries retain.

## The parts of every port

| Part | Semantics |
| --- | --- |
| Submission | Immediate admission of one request with a caller-chosen correlation identity. A refusal is the call's result, never a later event, and a value, not a fault. Synchronous when the backend can decide without waiting; asynchronous only if the backend needs a fresh hardware reading, with a bounded wait that depends on no other submission or event |
| Events | One asynchronous stream of owned events with exactly one consumer; loss is counted, never silent (the receive port's keeper counts each frame it had no place for) |
| Capabilities | What the backend supports, read before submission |
| Lifecycle | Enable, disable and cancellation of submitted work, each with a terminal event; disable ends the work in flight first |

- **Correlation identities.** Each port has its own identity type, so a
  completion of one port cannot be taken for another's work.
- **One consumer.** Users that share a port share it through a router that
  owns the stream and dispatches by identity. Taking an event only dequeues
  it. Timed work the backend does in software runs in its driver, which owns
  the radio by value and serves the port's requests as messages.
- **A port exists only while its backend is installed.** Installation hands
  out the port (for the protocol's consumer) and a control (for the
  composition: the backend's own operations such as statistics and diagnostic
  reads); uninstall consumes both, so "not installed" is never a refusal.
- **Capabilities are limits.** What a backend sends and receives (bands, rates,
  the longest aggregate, window sizes) is a constant record of its type, and a
  backend that does not do a thing says so there: one that aggregates nothing
  has the limit of one subframe. A value outside a limit is refused as
  unsupported, at build where it is a constant, and that refusal means nothing
  else. What an installation has places for (key places, group key slots,
  agreements) is its layout. Why a backend lacks something is written in its
  documentation, not in code.
- **Shared RF path.** Protocols name themselves with `RadioClient`
  (`oer-protocols-radio-contracts-coex`) and name each request by the port's own `Operation`
  enum; the chip family's coexistence owner maps both onto its arbitration
  below the port. There is no urgency level.
- **Names.** `*Port` is a portable contract trait, `*Service` a portable state
  machine that consumes ports, `*Hardware` a chip or family register seam
  below a port.

Shared-PHY work (calibration, tracking, retune) is not a lifecycle operation
of a port: it is the PHY owner's ([architecture](architecture.md#radio-system)).
