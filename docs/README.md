# Documentation

Cross-cutting documents, and where every other statement lives. A statement has
one home; a page that needs it links there and does not repeat it.

| What is said | Its home |
| --- | --- |
| A rule, which decides every day | [CLAUDE.md](../CLAUDE.md). Some rules have a half on a page and name it: **Where code goes** ([layout](repository-layout.md)), **Unsafe** ([unsafe](unsafe.md)), **Errors stay errors** ([operation results](architecture.md#operation-results)), **Terminal decisions** ([fatal decisions](architecture.md#fatal-decisions-and-reset)), **Names** ([names](architecture.md#names-of-standard-mechanisms)), and **Execution** for who raises a signal ([execution](architecture.md#execution)) |
| Why the system is as it is, and the halves of rules named above | [architecture](architecture.md) |
| What holds a rule | [rules and their checks](rules-and-their-checks.md) |
| A subject that crosses packages | its topic page, below |
| What a package holds, its contract and its limits | the package's `README.md` |
| What an item does and asks | its rustdoc (`cargo doc`) |
| A fact of the hardware: a register, a code, a region, a line | the chip's facts and the register model, with its `SOURCE:`; the code is rendered from them |
| A list that a test holds (roles, the packages with `unsafe`, deviations) | the test. The page on `unsafe` is compared with it; where another page shows such a list, the test is right and the page is corrected |

## Topic pages

- [Architecture](architecture.md): the guide to the system, its division and the reasons
  of its rules; read with [CLAUDE.md](../CLAUDE.md) before any task.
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
