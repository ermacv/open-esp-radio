# oer-portable-curve-software

The RustCrypto P-256 arithmetic as an engine of `oer-portable-crypto`'s
`curve`: `run` takes one operation and answers its completion. It is
software, so it has no stop of its own. A composition without a curve block
chooses it, and a protocol's tests run on it; no code answers a block's stop
with it.

One operation runs to its end on the caller's task. How long it takes on a
chip is not measured (`curve`'s operations are requests for that reason): a
composition runs it where its task may be held that long.

The points of the `p256` crate are used here, so that a protocol that asks for
an operation links none of them. `oer-protocols-ieee80211-core-security-rsn`
takes `p256` too, for its arithmetic modulo p and n, and for the station's
SAE, which still computes inside its step (the layers' external-crate rule).

```console
cargo test -p oer-portable-curve-software
```
