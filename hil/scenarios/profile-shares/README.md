# profile-shares

The host program over the probe
[`esp32s31-profile-shares`](../../probes/esp32s31-profile-shares/README.md):
whether a profile says the shares that are known.

| Case | What it runs | Passes when |
|---|---|---|
| `known-shares` | 20 turns of 50 ms, sampled every 251 us | `thread_spins` has 60 per cent at level 0 and `handler_spins` 20 above it, each within 3 points |
| `hart-1` | the same run; hart 1 turns beside it, its interrupts masked | `long_spins` has 70 per cent of hart 1 and `short_spins` 30, each within 3 points |
| `cost` | the same with and without the sampler | measured: what a tick takes of the hart |

**The profile sees its own taking.** The console's task, which tells the ticks, has some three
per cent of the samples of `known-shares`: the most of it writes the frames. The wake of it, one in 30
ticks, shows as `context_task`, `running_context` and the signal's functions, a tenth of a per
cent each. The sampler's handler samples nothing of itself: `cost` tells it, with the console's part.

Of 4 000 samples a share of 60 per cent has a standard error of 0.8 points.

Run it with `cargo hil run profile-shares --board <board>`.
