# Analog register space vocabulary (analog-i2c)

`oer-chips-family-registers-analog-i2c` holds the values the Espressif
analog register space is described in: `AnalogField` (bits `msb..=lsb` of
one byte register, with checked insertion and extraction), `Dictionary`
and its `Code` (a field's named values and a code that fits them),
`BlockCode`,
`ByteAddress`, the analog I2C master's two hosts (`Host`), a block's
`Route` and a `CaptureRegister` of a reviewed read epoch. They perform no
access.

A field's values are a parameter of its type. `AnalogField<A>` takes a
code, `u8`, and refuses one wider than the field. `AnalogField<A, D>` is
the field typed with its dictionary `D`: it is built only when `D`'s width
is the field's, and it places a `Code<D>` without a refusal. The PAC
renders a field with named values as such a field and its dictionary as an
enum whose every value's code is built in a const block.

A chip's PAC writes its generated `analog_i2c` dictionary in these types,
so the crate sits below the PAC and depends on nothing. The chip's analog bus
IP block (`ip/i2c-ana-mst`) takes its hosts.

`AnalogField::insert_truncated` keeps only the low field bits of a byte
input; the layer test counts its calls (`TRUNCATIONS`).
