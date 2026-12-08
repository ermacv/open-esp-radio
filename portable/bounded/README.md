# oer-portable-bounded

What is closed when it compiles: values whose bound is a constant of
their type, made only by a checked constructor or a conversion that
loses nothing.

- `Index<COUNT>`: a number below `COUNT`, an element of a table. A
  table is read through its index (`read`, `entry`, `slot`), which
  reduces the index below the table's length where it reads.
- `Length<MAX>`: a length of at most `MAX`, the admitted prefix of an
  array of `MAX` items.
- `bits::U8`, `U16`, `U32`, `U64<WIDTH>`: a number of exactly `WIDTH`
  bits, stored in the narrowest raw type that holds the field. A field
  is cut out of a word and placed back by its geometry (`field::<START>`,
  `place::<START>`, the same shift and mask as a literal accessor); no
  constructor keeps the low bits of any value. The wire's fields and a
  register's fields are both these numbers.
- `Set<M>`: a set of the members of one enum, a bit a member, its place
  in its enum. `members!` makes an enum a set's members and proves at
  compile time that each place is its position and has one of 32 bits.
  A set's operations are `const fn`; its word leaves this crate only for
  the hand-over's latch, inside `portable/`.
