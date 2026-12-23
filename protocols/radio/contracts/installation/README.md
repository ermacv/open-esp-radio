# Radio port vocabulary

`oer-protocols-radio-contracts-installation` holds the vocabulary radio ports share: an
installation's parts, issued once, and the radio clock.

| Value | Meaning |
| --- | --- |
| `Mint`, `branded`, `PoolSet`, `PoolBuilder`, `Pools` | The one issuance of an installation's parts: `branded` runs an installation with a fresh brand, one `Mint` of its layout, which issues the whole set once, and the brand's one `Grant` (`oer-portable-memory-hand-over`), which its circulation of memory consumes |
| `PoolPath`, `Root<Id>`, `Child<Parent, INDEX>`, `PathIdentity`, `LocalId` | Sealed component paths of a layout and the identity at their root. A type alone grants nothing |
| `ClockInfo<D>`, `RadioStamp<D>`, `ClockSample<D>`, `ClockError` | `ClockInfo<D>` states a port's resolution and its relation to monotonic time (`monotonic`, `None` when none exists); `RadioStamp<D>` and `ClockSample<D>` are the radio-to-monotonic `Stamp` and `RelationSample` of `oer-portable-time-values`, which holds the relation of two clock domains and its one projection both ways ([time](../../../../docs/time.md)); `ClockError` says why a reading could not be taken |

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
