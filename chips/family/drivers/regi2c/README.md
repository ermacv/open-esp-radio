# Analog register bus: parallel writes (regi2c)

`oer-chips-family-drivers-regi2c` holds the chip-neutral parallel write of
the Espressif PHY's analog register bus: byte registers behind an analog
I2C master with two hosts.

`ParallelTransition` is `phy_i2c_paral_write_num`: install the parallel host
map, publish each pair of host commands, wait for host 0 and then host 1
idle, and restore the normal map. It exposes `action()`, the next step, and
`advance()`, which records that the step completed; `pair_index()` names the
pair being published or awaited. The host of an idle wait, `Host`, is the
analog register space's vocabulary (`oer-chips-family-registers-analog-i2c`).

The transition touches no bus and holds no delay or deadline: the executor
that drives it owns every wait. The ESP32-S31 drives it in the retained
wake's parallel stage (`chips/family/radio/phy`'s `i2c`). The S31's whole
transactions (byte, field, command memory) are not this crate's: they are
the HAL's analog bus device, plain functions over the master.
