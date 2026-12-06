# Blobray's assembled fixtures

The tests of `oer-tools-analysis-cli` read RV32 objects that LLVM made, so
that Blobray is checked against LLVM's own encodings, sections, symbols and
relocations. Each object here was assembled by the pinned toolchain
(`rust-toolchain.toml`) from the source beside it, which is this
repository's own text: these are our objects, not captured binaries. A test
finds the object by its source's text (`read_uses.rs`'s `FIXTURES`), so a
source that changes without its object fails the test that uses it.

An object is made by hand, never by a test. From this directory, for every
`NAME.rs` but `linked_rom.rs`:

```sh
rustc --target riscv32imac-unknown-none-elf --crate-type lib --emit=obj \
  --edition=2024 -C panic=abort NAME.rs -o NAME.o
```

and the linked image `linked_rom.elf`:

```sh
rustc --target riscv32imac-unknown-none-elf --crate-type bin --edition=2024 \
  -C panic=abort -C link-arg=--entry=rom_body -C link-arg=--no-gc-sections \
  -C link-arg=-Ttext=0x40000000 linked_rom.rs -o linked_rom.elf
```

`linked_alias_caller.rs` names `rom_body`'s address in `linked_rom.elf`
(`0x40000000`); an image linked anew is followed by that source and its object.

| Object | Source | Bytes |
|---|---|---|
| `argument_summaries.o` | `argument_summaries.rs` | 6796 |
| `call_results.o` | `call_results.rs` | 4236 |
| `collision_caller.o` | `collision_caller.rs` | 916 |
| `collision_other.o` | `collision_other.rs` | 732 |
| `contract_conflicts.o` | `contract_conflicts.rs` | 932 |
| `exact_sinks_01.o` | `exact_sinks_01.rs` | 816 |
| `exact_sinks_02.o` | `exact_sinks_02.rs` | 820 |
| `exact_sinks_03.o` | `exact_sinks_03.rs` | 852 |
| `exact_sinks_04.o` | `exact_sinks_04.rs` | 820 |
| `exact_sinks_05.o` | `exact_sinks_05.rs` | 828 |
| `exact_sinks_06.o` | `exact_sinks_06.rs` | 832 |
| `exact_sinks_07.o` | `exact_sinks_07.rs` | 840 |
| `exact_sinks_08.o` | `exact_sinks_08.rs` | 836 |
| `exact_sinks_09.o` | `exact_sinks_09.rs` | 812 |
| `exact_sinks_10.o` | `exact_sinks_10.rs` | 812 |
| `exact_sinks_11.o` | `exact_sinks_11.rs` | 968 |
| `finite_rmw.o` | `finite_rmw.rs` | 6656 |
| `idf_contracts_01.o` | `idf_contracts_01.rs` | 820 |
| `idf_contracts_02.o` | `idf_contracts_02.rs` | 820 |
| `idf_contracts_03.o` | `idf_contracts_03.rs` | 820 |
| `idf_contracts_04.o` | `idf_contracts_04.rs` | 820 |
| `idf_contracts_05.o` | `idf_contracts_05.rs` | 820 |
| `idf_contracts_06.o` | `idf_contracts_06.rs` | 820 |
| `idf_contracts_07.o` | `idf_contracts_07.rs` | 820 |
| `idf_contracts_08.o` | `idf_contracts_08.rs` | 820 |
| `idf_contracts_09.o` | `idf_contracts_09.rs` | 812 |
| `idf_contracts_10.o` | `idf_contracts_10.rs` | 732 |
| `idf_contracts_11.o` | `idf_contracts_11.rs` | 728 |
| `idf_contracts_12.o` | `idf_contracts_12.rs` | 816 |
| `idf_contracts_13.o` | `idf_contracts_13.rs` | 816 |
| `linked_alias_caller.o` | `linked_alias_caller.rs` | 824 |
| `linked_caller.o` | `linked_caller.rs` | 1208 |
| `linked_rom.elf` | `linked_rom.rs` | 5140 |
| `named_callee_external.o` | `named_callee_external.rs` | 728 |
| `preservation_witnesses.o` | `preservation_witnesses.rs` | 892 |
| `read_uses.o` | `read_uses.rs` | 6668 |
| `refused_audit_memory.o` | `refused_audit_memory.rs` | 3432 |
| `shared_port.o` | `shared_port.rs` | 2480 |
| `stored_provenance.o` | `stored_provenance.rs` | 1448 |
| `stored_scoped.o` | `stored_scoped.rs` | 1056 |
| `unknown_stack.o` | `unknown_stack.rs` | 756 |
