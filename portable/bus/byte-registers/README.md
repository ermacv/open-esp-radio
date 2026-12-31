# Byte register vocabulary (byte-registers)

`oer-portable-bus-byte-registers` holds the values a space of
8-bit registers by index is described in, whatever carries it: `ByteField`
(bits `msb..=lsb` of one byte register, with checked insertion and
extraction), `Dictionary` and its `Code` (a field's named values and a
code that fits them) and `FieldValue` (a value placed in one field). They
perform no access.

A field's values are a parameter of its type. `ByteField<A>` takes a
code, `u8`, and refuses one wider than the field. `ByteField<A, D>` is the
field typed with its dictionary `D`: it is built only when `D`'s width is
the field's, and it places a `Code<D>` without a refusal. The PAC renders a
field with named values as such a field and its dictionary as an enum
whose every value's code is built in a const block.

A field's address type is its transport's: the analog I2C blocks'
`Address` of the analog space (`oer-ip-espressif-i2c-ana-mst-block`), or `ByteIndex`, a
register's index in a device that a memory controller's command port
reaches. A chip's PAC
writes its generated dictionaries of both in these types, so the crate
sits below the PAC and depends on nothing.

`ByteField::insert_truncated` keeps only the low field bits of a byte
input; the layer test counts its calls (`TRUNCATIONS`).
