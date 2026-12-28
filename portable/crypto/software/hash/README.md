# oer-portable-crypto-software-hash

The RustCrypto compressions of SHA-1 and SHA-256 as a hash engine of
`oer-portable-crypto-contracts-engine`: `SoftwareHash`, whose run erases its block on drop. Its
`Stop` is `core::convert::Infallible`: it cannot stop, so its callers have no engine error path.
A composition without an accelerator, or a protocol's own software step, chooses it; no code
answers an accelerator's stop with it.

The external `sha1` and `sha2` crates are normal dependencies here alone among the product crates
(the layers' external-crate rule).

```console
cargo test -p oer-portable-crypto-software-hash
```
