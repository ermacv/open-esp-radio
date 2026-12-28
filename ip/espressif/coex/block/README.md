# The coexistence

`COEX` arbitrates the one antenna between the modem's radios. A radio asks by a timer of the block:
from the timer's target on, its request stands with a priority of four bits. The hardware decides by
priority and says nothing of it: no word tells that the air was granted, lost or taken back.

The seven timers are alike, four words each, and each has one user of its own: zero to four are the
radios' schedule's, five protects the PHY's calibration, six is the vendor's for a transmitted Null.
So a user's timer is a division. Behind them lies the arbitration with a radio outside the chip.

`grant_protect` is the PHY's request: `GrantProtect::clocked` takes the proof that the block's clock is
on (`mmio`'s `ClockedBy`), and `Clocked::request` gives the guard whose end withdraws the request.

`registers` is rendered from the unit's facts (`../facts/`). The unit names no chip: a chip's
register model makes the instance a type, binds the clock and the reset, and says which divisions
have an owner. No vendor header describes the block's words.
