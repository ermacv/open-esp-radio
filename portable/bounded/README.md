# oer-portable-bounded

What is closed when it compiles: values whose bound is a constant of
their type, made only by a checked constructor or a conversion that
loses nothing.

- `Index<COUNT>`: a number below `COUNT`, an element of a table. A
  table is read through its index (`read`, `entry`, `slot`), which
  reduces the index below the table's length where it reads.
- `Length<MAX>`: a length of at most `MAX`, the admitted prefix of an
  array of `MAX` items.
- `Set<M>`: a set of the members of one enum, a bit a member, its place
  in its enum. `members!` makes an enum a set's members and proves at
  compile time that each place is its position and has one of 32 bits.
  A set's operations are `const fn`; its word leaves this crate only for
  the hand-over's latch, inside `portable/`.
