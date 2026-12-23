# Trace records

`oer-portable-records-trace` is a portable `no_std` crate without `unsafe` code, shared by
the target and the host decoder. It holds the record a trace keeps of an
observed event, the ordering of caller-owned record slices and the
description of a record on the host. The events and the observer an owner
reports them to are [the observer contract](../contracts/observer/README.md)'s.
It has no global recorder, clock, placement, persistence or boot policy; the
platform's recorder (`oer-soc-espressif-family-platform-runtime::trace`) owns
those.

`Record` is the 16-byte entry: a tag, the event's kind, its time and its two
words. `oldest_first` orders a slice by its cyclic tags. `event_set!` and
`Describer` render records by set; an unknown kind prints generically.
