# Blobray domain

`oer-tools-analysis-blobray-domain` owns Blobray's inventory, image layout, data, audit and
register-access records and its byte/record ports. Identities, errors,
run control, working memory and the function decoding and lifting contracts
belong to [`oer-tools-analysis-riscv-model`](../riscv-model/README.md), its only internal
dependency. It has no filesystem, database, backend or frontend dependencies.

[Inventory records](src/lib.rs) retain lossless names and the
`ArtifactInventory` of one executable with its container kind, member
completeness, objects and diagnostics. Recorded malformed ELF references
remain coverage diagnostics.

[Streaming ports](src/stream.rs) feed ELF consumers (`ElfSink`) from the
model's `ByteSource`. Callbacks borrow records for one call; retaining copies
requires consumer-owned capacity.

[Image values](src/image.rs) own the bounded RV32 address region
`ImageRegion`.

[Data values](src/data.rs) identify exact captured ranges and their spans; file
offsets and executable VMAs are distinct values. [Register accesses](src/registers.rs)
are observations of analyzed functions, blocked functions and gaps.
