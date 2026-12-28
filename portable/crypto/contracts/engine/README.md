# oer-portable-crypto-contracts-engine

What a protocol and whoever computes for it agree on, so that neither knows
the other: the AES-128 key's owner (`Aes128Key`, which erases itself on drop)
and the engine, a hash's compression, the operations on the curve P-256 and the source of random
octets. What is computed over the engine is
[`oer-portable-crypto-modes`](../../modes/README.md)'s.

A step of a protocol is lent the synchronous AES-128 engine and the key for a
call. No operation outlives the call, so the engine and the key are the
caller's again on return.

The engine and its keyed view (`Aes128Engine`, `BlockEngine`) name what a
key or a block may answer besides its result, `Stop`:
`core::convert::Infallible` for a software engine, whose callers then have no
engine error path, and `EngineStopped` for one that may stop. The stop
carries nothing; what the engine observed is its driver's record.

`hash` lends the compression of SHA-1 or SHA-256 (`HashEngine<H>`) for a run of blocks. A run
begins with a block of zeros; `HashRun::write` replaces its first words, at most sixteen by the
compiler's word, and the others stay, so a message whose end is the same each time is written once.
`HashRun::compress` hashes the block from an `Origin`, the hash's initial state, a given one or
the one in the place of the answer, and writes the state behind it into that place: nothing secret is
returned by value. The end of the run erases what it left in the engine. Words hold octets, the
first the least significant.

`engines::Engines` is the set of both that a step of a protocol is lent, with one `Stop`: a step has one
end for a stop, whichever engine it was. `Pair` is the set of two engines.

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
askers, and its owner orders them. An operation that crosses to an owner in another task takes copies of
its operands along, erased with it (`Question`), and stays whole until its answer. Whoever computes
is an `Engine`: it starts an operation and its end is awaited. The module has no engine of its own: the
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

The crate is sans-IO: no unsafe code, allocation or runtime panic path. It
denies unwrap, expect, panic, unreachable, todo, unimplemented,
indexing/slicing, arithmetic-side-effect, disallowed-method and
disallowed-macro Clippy lints; the root's `clippy.toml` holds the catalogue.
