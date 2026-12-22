# Analog register space transport (analog-i2c)

`oer-soc-espressif-family-registers-analog-i2c` holds the transport of the
Espressif analog register space: `BlockCode`, `ByteAddress`, the analog
I2C master's two hosts (`Host`), a block's `Route` and a `CaptureRegister`
of a reviewed read epoch. They perform no access.

The fields of the space's byte registers, their dictionaries and placed
values are the shape's vocabulary,
`oer-portable-values-byte-registers`, which every space of 8-bit
registers by index shares.

A chip's PAC writes its generated `analog_i2c` dictionary in these types
and the shape's, so the crate sits below the PAC and depends on nothing.
The chip's analog bus IP block (`ip/i2c-ana-mst`) takes its hosts.
