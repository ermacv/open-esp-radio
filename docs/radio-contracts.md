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

## What every contract holds to

- **A contract is cut by plane.** Each part is a trait of its own, and a core is bound on the
  parts that it uses: the radio's life, the transmit side, receive, the writes of a link and
  those of a controller, the facts.
- **Every right is a value.** An installation makes its rights once, branded by it; a
  transition takes the right it needs and gives the next. So a call with a spent, a stale or a
  foreign right cannot be written, and no call refuses for a state that its caller holds.
- **What is given is accepted at its call.** Before it there is a refusal with its owners back,
  after it an end. The end is asked of the port by the one that holds the port, in its turn, and
  carries what the caller laid beside the work: no identity chosen by a caller, and no stream of
  events.
- **The port says facts, and once each.** Whether something ended, whether something came, when to
  look again, and that the port needs its stop. The last has no payload: what was observed goes to
  the backend's diagnostic record ([an anomaly is an indication](../CLAUDE.md#code)).
- **One owner.** One task holds the port and serves it; who else needs the radio asks that task,
  by the hand-over between them.
- **What is set up is taken down.** A stop ends each work in flight, drops nothing that its
  caller laid, and leaves the port in the state that its start begins from. An installation ends by
  its retirement and its release, which take every right and give the parts back.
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
- **Names.** A trait of a contract that a backend fulfils is a `*Port`.

Shared-PHY work (calibration, tracking, retune) is not a lifecycle operation
of a port: it is the PHY owner's ([architecture](architecture.md#radio-system)).
