# Family PHY driver

Safe PHY operations over chip-owned register ports, with no dependency on a
chip, PAC, executor or terminal owner:

- `analog_i2c`: RF/baseband power order and the conditional analog reset pulse.
- `pbus`: debug/work-mode ordering and one completion observation before clear.

The analog bus's transactions, the retained wake's parallel pairs among
them, are the chip's analog bus IP block (`ip/i2c-ana-mst`). The HAL supplies atom
ports, fixed vendor write series, exclusive register custody and restore backing.
Registration, SAR transfer, exact consuming reunion and cancellation remain
obligations of those affine owners. The family driver owns no fatal slot
or reset callback. Calibration and tracking orchestration retain their current
S31 bindings.

Host regressions record port edges. These tests establish operation order,
not hardware timing or radio qualification.
