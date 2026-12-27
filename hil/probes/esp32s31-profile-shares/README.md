# esp32s31-profile-shares

The profile's own check: two harts, each of which spends known shares of its time in
two functions. Of each turn of 50 ms `thread_spins` takes 30 at the task's level,
and `handler_spins` 10 in a timer's handler at level 2; the rest is the
executor's wait. The sampler ticks from level 6.

Hart 1 turns for good with its interrupts masked: of each 50 ms `long_spins` takes 35 and
`short_spins` the rest. The sampler sees it from hart 0, by the bus monitor.

The verdict is `cargo hil run profile-shares`'s
([scenario](../../scenarios/profile-shares/README.md)).
