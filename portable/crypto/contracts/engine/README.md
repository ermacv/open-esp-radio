# oer-portable-crypto-contracts-engine

The AES-128 key owner, the engine contract and the mode algorithms over it,
the operations on the curve P-256 and the source of random octets, shared by
every protocol that needs them.

An operation is a function over what its caller lends it for the call: a
synchronous AES-128 engine, the key (`Aes128Key`, which erases itself on
drop) and the buffer it works in place. No operation outlives the call, so
the engine, the key and the buffer are the caller's again on return.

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

The engine and its keyed view (`Aes128Engine`, `BlockEngine`) name what a
key or a block may answer besides its result, `Stop`:
`core::convert::Infallible` for a software engine, whose callers then have no
engine error path, and `EngineStopped` for one that may stop. The stop
carries nothing; what the engine observed is its driver's record.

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

`curve` is the other form of an operation: a request and its completion, for
the operations on P-256, which take longer than a step may hold its
task. An `Operation` lends its operands for the start and carries `Asked`, the
one maker of its `Completion`: typed by the asker and by the kind of the
operation, not copied, and spent by the answer or by the engine's stop. A
completion has no other constructor, and says no kind. The state of a core in
which an operation is out is a type, a `Step`: it asks for one `Kind` and its
completion is read by it as that kind's answer, so a step that asks for one
and reads another does not compile. `Scalar` is 1 to n - 1 and a `Point` is
on the curve and not infinity, and only an engine's answer makes one. A `Candidate` is a point or none
and does not say which before its protocol asks (`Candidate::point`): several
are joined by masks to the first point among them. That one
operation is out at a time is each asker's promise; an engine has several
askers, and its owner orders them. The module has no engine: the
software one is `oer-portable-crypto-software-curve`.

Five operations: a product, a sum and a point's check are an engine's own; the
map of 48 octets to a point (the simplified SWU method) and the point of an x
coordinate are procedures of `curve::procedure`, written once over an engine's
one multiplication modulo p (`Modular`). Each takes one power, (p - 3) / 4,
which gives a root and an inverse together, and no division: a map is 286
products in 37 turns, the point of an x 268 in 35, for every value. A
procedure is a state that its owner turns, at most eight products a turn, and
that erases itself on drop; whether anything runs between two turns is the
owner's.

`random::RandomSource` is the source of random octets, lent to a step beside
the engine. A draw may be refused (`RandomRefused`, which carries nothing),
and the refusal is an outcome of the operation that needed it, never a dummy
value. `random::draw` gives an array of fresh octets.

With `test-support`, `conformance::key_unwrap_rfc3394` runs an engine through
the RFC 3394 §4.1 vector, a changed ciphertext, two invalid lengths and an
unwrap after a refusal, each through `rfc3394::unwrap`.

The crate is sans-IO: no unsafe code, allocation or runtime panic path. It
denies unwrap, expect, panic, unreachable, todo, unimplemented,
indexing/slicing, arithmetic-side-effect, disallowed-method and
disallowed-macro Clippy lints, and its local Clippy configuration includes the
common bans and the complete sans-IO catalogue.
