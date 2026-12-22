# profile-shares

The host program over the probe
[`esp32s31-profile-shares`](../../probes/esp32s31-profile-shares/README.md):
whether a profile says the shares that are known.

| Case | What it runs | Passes when |
|---|---|---|
| `known-shares` | 20 turns of 50 ms, sampled every 251 us | `thread_spins` has 60 per cent at level 0 and `handler_spins` 20 above it, each within 3 points |
| `cost` | the same with and without the sampler | measured: what a tick takes of the hart |

Of 4 000 samples a share of 60 per cent has a standard error of 0.8 points.

Run it with `cargo hil run profile-shares --board <board>`.
