# oer-portable-crypto-modes

What is computed over an engine
([`oer-portable-crypto-contracts-engine`](../contracts/engine/README.md)), AES-128's or a hash's, one
copy of each algorithm.

An operation is a function over what its caller lends it for the call: the
engine or its keyed view, the key and the buffer it works in place. No
operation outlives the call, so the three are the caller's again on return.

The RFC 3394 algorithm has one copy, in `rfc3394`, over RFC 3394's own layout
in both directions: the integrity register's semiblock, then the registers,
which hold the key data. `rfc3394::unwrap` runs the index-based unwrap in
place over the whole buffer and answers the plaintext as the slice after the
first semiblock; `rfc3394::wrap` takes a semiblock of room, then the
plaintext, and leaves the whole buffer the ciphertext. Nothing moves, and the
buffer is split once, at admission. A length refusal loads no key and leaves
the buffer as it was; after admission, an integrity failure or the engine's
stop clears the whole buffer. The key is in the engine from its load to its
keyed view's drop, within the call, and the block is erased on every exit.
Errors are properties of the data (`InvalidLength`, `IntegrityCheckFailed`)
or the engine's stop (`Engine`).

`ccm` (RFC 3610, thirteen-byte nonce, MIC length checked at compile time) and
`cmac` (RFC 4493, `tag` and `verify` over a message given in pieces) run
over the same keyed `BlockEngine`, so a software block and a hardware
accelerator share one copy of each mode. A stop is the operation's `Engine`
error: CCM erases the body it was decrypting or encrypting, and a CMAC
computation ends with the call that holds it, so nothing of it is fed
again. Both
compare tags in constant time and erase their chaining values on every exit.
The host tests check them against RustCrypto's `ccm` and `cmac`, RFC 4493's
examples and a refusal at every block.

**Over a hash's compression**, SHA-1's or SHA-256's:

| Module | What it is |
| --- | --- |
| `hash` | the digest of a message in pieces: the padding of FIPS 180-4 |
| `hmac` | RFC 2104. `Key` is the place of the two states behind the key's pads, hashed once for all its codes; `tag` and `verify` take one message under a key of its own |
| `hkdf` | RFC 5869: `extract` puts its key into an HMAC's `Key` at once, `expand` is under it |
| `pbkdf2` | RFC 8018: `Block`, one block of a key, which its owner turns as many rounds at a time as it may hold the engine. A turn writes the end of the rounds' message once, and of each round the digests alone |

What they answer they write into the caller's place, and a stop erases it. A `Key`, a `Block`, and
every block and digest on the way are erased on drop or before the return.

With `test-support`, `conformance::hashes` runs a hash engine through the standards' vectors of a
digest, HMAC and PBKDF2, and `conformance::key_unwrap_rfc3394` runs an engine through
the RFC 3394 §4.1 vector, a changed ciphertext, two invalid lengths and an
unwrap after a refusal, each through `rfc3394::unwrap`.

The crate is sans-IO: no unsafe code, allocation or runtime panic path. It
denies unwrap, expect, panic, unreachable, todo, unimplemented,
indexing/slicing, arithmetic-side-effect, disallowed-method and
disallowed-macro Clippy lints; the root's `clippy.toml` holds the catalogue.
