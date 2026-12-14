# Addresses of an analysed image

`oer-tools-analysis-address` holds the positions and extents of an analysed
32-bit image, for every reader of one. It holds no fact of an instruction
set: the instruction decoder, the ELF readers, the stack analysis, Blobray
and the vendor comparisons read the same types.

- `Address<S>` is a position in one space, named by its marker: `Image`
  (the linked image's VMAs) or `Section` (one section of a relocatable
  object, numbered from the section's start). Positions of two spaces do
  not compare.
- `Offset` is an offset or an extent: the bytes from one position to a
  later one, such as a function's, a section's or a read's extent, a
  stack's depth or a field's size.
- `Wider` is a file's field refused where it would become an address or
  an offset past 32 bits (`Address::of_field`, `Offset::of_field`).

The arithmetic is named and checked, never an operator. An address less an
address is an offset; an address and an offset is an address; an address
less an offset is an address. Extents add, subtract and multiply by a
count. Each answer is an `Option`, none past the space or below zero.

It builds for the host and `no_std`, has no dependency, and forbids
`unsafe`. The width of a load or a store is the instruction set's, and
stays in `oer-tools-analysis-riscv-decode` (`Width`), as does an
instruction's `Length`, whose `Offset` the decoder gives.
