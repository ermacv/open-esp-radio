# The radio's front end

`FE` stands between the baseband and the RF circuits: the channel's frequency with the memory that
its change plays, the tones and the correction of I and Q, the converters, the estimator of a
receive, the power detector, and the parallel bus to the RF circuits (PBUS) with its memory.

`registers` is rendered from the unit's facts (`../facts/`), and in `registers::layouts` the
records of the frequency's memory. The unit names no chip: a chip's register model makes the
instance a type, binds the clocks and the resets, and says which divisions have an owner. No vendor
header describes the block; another generation has the same words at other offsets.
