# What the radios' contracts share

`oer-protocols-radio-contracts-installation` holds an installation's parts,
issued once, and the radio clock.

| Value | Meaning |
| --- | --- |
| `Mint`, `branded`, `PoolSet`, `PoolBuilder`, `Pools` | The one issuance of an installation's parts: `branded` runs an installation with a fresh brand, one `Mint` of its layout, which issues the whole set once, and the brand's one `Grant` (`oer-portable-memory-hand-over`), which its circulation of memory consumes. An installation that returns gives the proof of its end, its layout's `End`; one that never returns gives none |
| `PoolPath`, `Root<Id>`, `Child<Parent, INDEX>`, `PathIdentity`, `LocalId` | Sealed component paths of a layout and the identity at their root. A type alone grants nothing |
| `RadioStamp<D>` | an instant of a port's radio clock with the generation of its relation to monotonic time: the `Stamp` of `oer-portable-time-values` ([time](../../../../docs/time.md)) |

## Component authority and cost

`Root<Id>` is the path of a standalone layout belonging to identity `Id`. A
tuple adds one `Child` per component at each nesting level; custom factories
preserve the path they receive, including its `PoolPath::Identity`. The
default root is `Root<LocalId<'id>>` for the token's local brand.

`Mint<'p, Layout, Id>` issues `Layout::Pools<'p, Root<Id>>`. The brand `'p`
and the path's identity are separate invariant parameters: two parts with the
same brand and component index still differ when their identities differ.
Paths and identities occupy no storage and use no registry or claim latch.

Unit tests cover the paths of empty and nested layouts, and `tests/ui/` the
closed identities. The rest of the contract is held where a part carries it,
by the arbiter's authority of the Wi-Fi port
([its cases](../../../ieee80211/contracts/lower-mac/tests/ui)): a foreign
installation, the same component twice, a nested one, a foreign identity and
an escape from the brand. The crate allocates no heap memory and contains no
unsafe code.
