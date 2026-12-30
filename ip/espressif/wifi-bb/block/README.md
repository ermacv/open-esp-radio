# The Wi-Fi baseband

`WIFI_BB` turns received samples into the frame's octets and the octets to be sent into samples:
the receiver's gain control, the channel's width and frequency, the thresholds of a busy channel,
the noise floor, the settings of the transmitter and the baseband's own watchdog.

From `+0x1000` on lies its receive block, which vendors' headers name `WIFI_BB_BRX`. It answers on
a condition of its own: behind the baseband's bus clock, whose lack a load of the rest does not
feel, and without which a load of the receive block holds the hart. No division holds words of both.
The words before it have one too, `published`: with every clock running, a load did not end where the
power state of the SoC's part that the block lies in was not published. No source says what of that state the block wants.

The operations are methods of the divisions, one for one atom of register accesses, as the vendor's
bodies make them; what an operation of two blocks is, its driver makes of two calls. A chip's register
model gives the divisions shut (`mmio`'s `Shut`), the receive block's and the others each by its condition, and a proof that it is
there opens them (`StandsOn`): the owner of the clock's word and of the power state gives it, and the unit switches nothing. An index of a table of the receive
gain is `agc::GainIndex`, a channel's width `channel::PhyChannelWidth`.

`registers` is rendered from the unit's facts (`../facts/`). The unit names no chip: a chip's
register model makes the instance a type, binds the clocks and the reset, and says which divisions
have an owner. No vendor header describes the block's words.
