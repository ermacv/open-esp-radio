# oer-portable-crypto-software-curve

The RustCrypto P-256 arithmetic as an engine of `oer-portable-crypto-contracts-engine`'s
`curve`: `run` takes one operation and answers its completion. It is
software, so it has no stop of its own. A composition without a curve block
chooses it, and a protocol's tests run on it; no code answers a block's stop
with it.

One operation runs to its end on the caller's task. How long it takes on a
chip is not measured (`curve`'s operations are requests for that reason): a
composition runs it where its task may be held that long.

The `p256` crate is used here alone, so that a protocol that asks for an
operation links none of it (the layers' external-crate rule); the tests of
`oer-protocols-ieee80211-core-security-rsn` take it for a second computation.
The map and the point of an x are the contract's procedures over the crate's
field multiplication. A point enters the crate by its x and the parity of its
y, and leaves so: the crate's encoded points, whose accessors panic on a tag
they do not know, are not used.

```console
cargo test -p oer-portable-crypto-software-curve
```
