# esp32s31-profile-shares

The profile's own check: a hart that spends known shares of its time in two
functions. Of each turn of 50 ms `thread_spins` takes 30 at the task's level,
and `handler_spins` 10 in a timer's handler at level 2; the rest is the
executor's wait. The sampler ticks from level 6.

The verdict is `cargo hil run profile-shares`'s
([scenario](../../scenarios/profile-shares/README.md)).
