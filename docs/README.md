# Documentation

Cross-cutting documents. A component's own details live beside it, in its
`README.md` and rustdoc (`cargo doc`).

- [Architecture](architecture.md): goals, layers, execution, ownership,
  hardware, the radio system, ports, protocols and tools; read with
  [CLAUDE.md](../CLAUDE.md) before any task.
- [Radio contracts](radio-contracts.md): the principles every radio contract follows.
- [Time](time.md): clocks, stamps, alarms and their domains.
- [Execution notifications](execution-wakes.md): executor contexts, signals,
  wakers and the reviewed raw-waker inventory.
- [Network](network.md): the network stack and the Wi-Fi egress boundary.
- [Source policy](source-policy.md): what may enter the repository and how a
  recovered value records its source.
- [Protocol naming](protocol-naming.md): IEEE 802.11, Wi-Fi, IEEE 802.15.4,
  Bluetooth and module names.
- [Hardware errata](hardware-errata.md): hardware and ROM behaviour seen on the
  boards.
- [Repository layout](repository-layout.md): the roots, names and where
  things go.
- [Unsafe](unsafe.md): the unsafe boundary.
- [Rules and their checks](rules-and-their-checks.md): each rule of
  [CLAUDE.md](../CLAUDE.md) and what holds it: the build, a stand run, a
  report, review or nothing.
- [Hardware memory](hardware-memory.md): memory the hardware shares.
- [Memory and stacks](memory.md): regions, placement, stack contracts and
  image checks.

A recovered fact lies beside what it tells of: in a chip's `registers/evidence/`
and `vendor/` below [soc](../soc/), in a unit's `facts/` below [ip](../ip/).
