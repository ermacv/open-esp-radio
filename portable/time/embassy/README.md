# oer-portable-time-embassy

`EmbassyClock`: the contract of a clock and its timers
([`oer-portable-time-contracts-clock`](../contracts/clock/src/lib.rs)) over Embassy's
time driver, which an image's executor implements. A runtime and a driver take
the contract and never this adapter; an image binds the two. It names the
executor's clock and waits here to go to the executor
([known deviations](../../../docs/repository-layout.md#known-deviations)).
